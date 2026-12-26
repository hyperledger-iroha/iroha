import Orthogonal
import Prefix

/-!
Inverse-transform kernels on a complete coset in bit-reversed leaf order.
Ascending coefficient numbers split into two lane bits, row bits, then
high block bits. Only block zero contributes to the masked evaluation.
A separate degree test visits all the other blocks, including lane zero.
Both identities hold for every table of field values.
-/
namespace RankTwo.Transpose.FullDomain
open Setup Lean.Grind
variable {K : Type u} [Field K]

/-- Repeated doubling gives exponents d, 2d, 4d, ..., d·2^(n-1). -/
def product (u : K) : (n d : Nat) → Vec K n → K
  | 0, _, _ => 1
  | n+1, d, (r,t) => (1-r+r*u^d) * product u n (d*2) t

theorem product_geometric (u : K) (n d : Nat) (r : Vec K n) :
    product u n d r = geometric n (u^d) r := by
  induction n generalizing d with
  | zero => rfl
  | succ n ih =>
    obtain ⟨s,t⟩ := r
    rw [product,ih,geometric,Nat.mul_two,Semiring.pow_add]
    grind

/-- Weight of the all-zero high address. -/
def zeroWeight : (n : Nat) → Vec K n → K
  | 0, _ => 1
  | n+1, (r,t) => (1-r) * zeroWeight n t

/-- The low bits come first, as in the ascending FFT coefficient array. -/
theorem index_number (h m : Nat) (j : Bits m) (k : Bits h) :
    number (h+m) (plus h m j k) = number m j + 2^m * number h k := by
  induction m with
  | zero => simp only [plus,number,Nat.pow_zero,Nat.one_mul,Nat.zero_add,Nat.add_zero]
  | succ m ih =>
    obtain ⟨b,j⟩ := j
    change number ((h+m)+1) (b,plus h m j k) =
      number (m+1) (b,j) + 2^(m+1)*number h k
    rw [number,number,ih,Nat.pow_succ, Nat.mul_comm (2^m) 2, Nat.mul_assoc]
    omega

private theorem compound (u : K) (m k : Nat) : u^(m*k) = (u^m)^k := by
  induction k with
  | zero => simp only [Nat.mul_zero,Semiring.pow_zero]
  | succ k ih => rw [Nat.mul_succ,Semiring.pow_add,ih,Semiring.pow_succ (u^m)]

private theorem mle_sum (m n : Nat) (f : Bits n → Table K m) (a : Vec K m) :
    mle m (fun j => total n (fun i => f i j)) a =
    total n (fun i => mle m (f i) a) := by
  unfold mle dot
  rw [total_swap m n (fun i j => f i j * chi m a j)]
  congr 1
  funext j
  rw [mul_total]

private theorem zero_sum (n : Nat) : total n (fun _ => (0:K)) = 0 := by
  induction n with
  | zero => rfl
  | succ n ih => rw [total, ih]; grind

/-- Remove exactly the zero address, retaining every other coordinate. -/
def exceptZero (h : Nat) (f : Table K h) : Table K h :=
  fun k => if number h k = 0 then 0 else f k

theorem exceptZero_mle (h : Nat) (f : Table K h) (b : Vec K h) :
    mle h (exceptZero h f) b = mle h f b - f (zeros h) * zeroWeight h b := by
  induction h with
  | zero =>
    change (0:K)*1 = f ()*1 - f ()*1
    grind
  | succ h ih =>
    obtain ⟨r,t⟩ := b
    have low : (fun k => exceptZero (h+1) f (false,k)) =
        exceptZero h (fun k => f (false,k)) := by
      funext k
      simp [exceptZero,number,Nat.mul_eq_zero]
    have high : (fun k => exceptZero (h+1) f (true,k)) =
        (fun k => f (true,k)) := by
      funext k
      simp [exceptZero,number]
    rw [mle_next,mle_next,low,high,ih,zeros,zeroWeight]
    grind

/-- Each input row contributes a scalar multiple of a table of powers. -/
def summable (n : Nat) (op : Table K n → K) : Prop :=
  ∀ (f : Bits n → Table K n),
    op (fun j => total n (fun i => f i j)) = total n (fun i => op (f i))

theorem lift (n : Nat) (c : Coset K n) (y : Table K n)
    (op : Table K n → K) (kernel : K → K)
    (add : summable n op)
    (rule : ∀ u v : K, op (fun j => v * u^number n j) = v * kernel u) :
    dot n y (fun i => c.scale * kernel (roots n c.back c.undo i)) =
    op (recover c y) := by
  let u := roots n c.back c.undo
  let f := fun i j => y i * c.scale * (u i)^number n j
  have rep : recover c y = (fun j => total n (fun i => f i j)) := by
    funext j
    unfold recover f u
    congr 1
    funext i
    grind
  rw [rep,add f]
  unfold dot
  congr 1
  funext i
  rw [show op (f i) = y i * c.scale * kernel (u i) from rule _ _]
  unfold u
  grind

/-- The first 2^(m+2) ascending coefficients contain the value claim.
    Lanes s₁,s₂,s₃ weight the payload slots, and lane zero is ignored. -/
def masked (h m : Nat) (r : Vec K m) (s₁ s₂ s₃ : K)
    (f : Table K (h+(m+2))) : K :=
  total 2 (fun l => lanes s₁ s₂ s₃ l *
    mle m (fun j => f (firstBlock h (m+2) (address m l j))) r)

theorem masked_sum (h m : Nat) (r : Vec K m) (s₁ s₂ s₃ : K) :
    summable (h+(m+2)) (masked h m r s₁ s₂ s₃) := by
  intro f
  unfold masked
  rw [total_swap 2 (h+(m+2)) (fun i l => lanes s₁ s₂ s₃ l *
    mle m (fun j => f i (firstBlock h (m+2) (address m l j))) r)]
  congr 1
  funext l
  rw [total_scale,mle_sum m (h+(m+2))
    (fun i j => f i (firstBlock h (m+2) (address m l j)))]

theorem masked_powers (h m : Nat) (r : Vec K m) (s₁ s₂ s₃ u v : K) :
    masked h m r s₁ s₂ s₃ (fun j => v * u^number (h+(m+2)) j) =
    v * ((s₁*u+s₂*u^2+s₃*u^3) * product u m 4 r) := by
  have each (l : Bits 2) :
      mle m (fun j => v * u^number (h+(m+2)) (firstBlock h (m+2) (address m l j))) r =
        v * u^number 2 l * product u m 4 r := by
    have split : (fun j => v * u^number (h+(m+2)) (firstBlock h (m+2) (address m l j))) =
        (fun j => v * u^number 2 l * (u^4)^number m j) := by
      funext j
      rw [first_address,layout,Semiring.pow_add,stride]
      grind
    rw [split,mle_scale,mle_power,product_geometric]
  unfold masked
  simp only [each,total,lanes,number,Bool.false_eq_true,if_false,if_true]
  grind

/-- Evaluate the coefficient tensor with all low addresses of high
    block zero set to zero. All lanes participate in the degree test. -/
def high (h m : Nat) (a : Vec K m) (b : Vec K h) (f : Table K (h+m)) : K :=
  mle m (fun j => mle h (exceptZero h (fun k => f (plus h m j k))) b) a

theorem high_sum (h m : Nat) (a : Vec K m) (b : Vec K h) :
    summable (h+m) (high h m a b) := by
  intro f
  let g := fun i j => exceptZero h (fun k => f i (plus h m j k))
  have inner (j : Bits m) :
      exceptZero h (fun k => total (h+m) (fun i => f i (plus h m j k))) =
      (fun k => total (h+m) (fun i => g i j k)) := by
    funext k
    unfold g exceptZero
    by_cases hz : number h k = 0
    · simp only [hz,if_true,zero_sum]
    · simp only [hz,if_false]
  unfold high
  rw [← mle_sum m (h+m) (fun i j => mle h (g i j) b)]
  congr 1
  funext j
  rw [inner,mle_sum h (h+m) (fun i => g i j)]

theorem high_powers (h m : Nat) (a : Vec K m) (b : Vec K h) (u v : K) :
    high h m a b (fun j => v * u^number (h+m) j) =
    v * (product u m 1 a * (product u h (2^m) b - zeroWeight h b)) := by
  let t := product u h (2^m) b - zeroWeight h b
  have each (j : Bits m) :
      mle h (exceptZero h (fun k => v * u^number (h+m) (plus h m j k))) b =
      (v*t) * u^number m j := by
    have split : (fun k => v * u^number (h+m) (plus h m j k)) =
        (fun k => (v*u^number m j) * (u^(2^m))^number h k) := by
      funext k
      rw [index_number,Semiring.pow_add,compound]
      grind
    rw [split,exceptZero_mle,mle_scale,mle_power,(zero_digits h).1,Semiring.pow_zero]
    unfold t
    rw [product_geometric]
    grind
  unfold high
  rw [funext each,mle_scale,mle_power]
  change v*t*geometric m u a = v * (product u m 1 a * t)
  rw [product_geometric,Semiring.pow_one]
  grind

/-- The inverse starts at the reciprocal coset shift and steps by the
    inverse root in exactly the bit-reversed order used for the leaves. -/
theorem inverse_point {n : Nat} (c : Coset K n) (i : Bits n) :
    roots n c.start c.step i * roots n c.back c.undo i = 1 := by
  have e : c.step ^ reversed n i * c.undo ^ reversed n i = 1 := by
    rw [← CommSemiring.mul_pow,c.inverse,Semiring.one_pow]
  unfold roots
  have := c.shift
  grind

theorem low_transpose (h m : Nat) (c : Coset K (h+(m+2))) (y : Table K (h+(m+2)))
    (r : Vec K m) (s₁ s₂ s₃ : K) :
    dot (h+(m+2)) y (fun i =>
      let u := roots (h+(m+2)) c.back c.undo i
      c.scale * ((s₁*u+s₂*u^2+s₃*u^3) * product u m 4 r)) =
      masked h m r s₁ s₂ s₃ (recover c y) :=
  lift _ c y (masked h m r s₁ s₂ s₃)
    (fun u => (s₁*u+s₂*u^2+s₃*u^3) * product u m 4 r)
    (masked_sum h m r s₁ s₂ s₃) (masked_powers h m r s₁ s₂ s₃)

theorem high_transpose (h m : Nat) (c : Coset K (h+m)) (y : Table K (h+m))
    (a : Vec K m) (b : Vec K h) :
    dot (h+m) y (fun i =>
      let u := roots (h+m) c.back c.undo i
      c.scale * (product u m 1 a * (product u h (2^m) b - zeroWeight h b))) =
      high h m a b (recover c y) :=
  lift _ c y (high h m a b)
    (fun u => product u m 1 a * (product u h (2^m) b - zeroWeight h b))
    (high_sum h m a b) (high_powers h m a b)

/-- The complete 2^23-leaf table has a unique inverse transform. Both
    projections refer to that very same ascending coefficient array. -/
theorem wallet (c : Coset K 23) (y : Table K 23)
    (t : Vec K 15) (s₁ s₂ s₃ : K) (a : Vec K 17) (b : Vec K 6) :
    evaluations c (recover c y) = y ∧
    (∀ f, evaluations c f = y → f = recover c y) ∧
    dot 23 y (fun i =>
      let u := roots 23 c.back c.undo i
      c.scale * ((s₁*u+s₂*u^2+s₃*u^3) * product u 15 4 t)) =
      masked 6 15 t s₁ s₂ s₃ (recover c y) ∧
    dot 23 y (fun i =>
      let u := roots 23 c.back c.undo i
      c.scale * (product u 17 1 a * (product u 6 (2^17) b - zeroWeight 6 b))) =
      high 6 17 a b (recover c y) :=
  ⟨reencode c y, unique c y, low_transpose 6 15 c y t s₁ s₂ s₃, high_transpose 6 17 c y a b⟩

/-- An arbitrary full address is a concatenation of its two parts. -/
private theorem split_index (h m : Nat) (i : Bits (h+m)) :
    ∃ (j : Bits m) (k : Bits h), i = plus h m j k := by
  induction m with
  | zero => exact ⟨(),i,rfl⟩
  | succ m ih =>
    obtain ⟨b,i⟩ := i
    obtain ⟨j,k,hjk⟩ := ih i
    exact ⟨(b,j),k,congrArg (fun z => (b,z)) hjk⟩

private theorem bounded (m : Nat) (j : Bits m) : number m j < 2^m := by
  induction m with
  | zero => rw [number]; decide
  | succ m ih =>
    obtain ⟨b,j⟩ := j
    have := ih j
    rw [number,Nat.pow_succ]
    split <;> omega

private def vertex : (m : Nat) → Bits m → Vec K m
  | 0, _ => PUnit.unit
  | m+1, (b,j) => (if b then 1 else 0, vertex m j)

private theorem at_vertex (m : Nat) (f : Table K m) (i : Bits m) :
    mle m f (vertex m i) = f i := by
  induction m with
  | zero =>
    cases i
    change f () * 1 = f ()
    grind
  | succ m ih =>
    obtain ⟨b,j⟩ := i
    rw [vertex,mle_next,ih,ih]
    cases b <;> simp only [Bool.false_eq_true,if_true,if_false] <;> grind

private theorem mle_zero (n : Nat) (x : Vec K n) :
    mle n (fun _ => 0) x = 0 := by
  rw [mle,dot,total_scale]
  grind

/-- Vanishing at *every* point is equivalent to the coefficient degree
    bound. A single sampled challenge does not imply this equivalence. -/
theorem degree (h m : Nat) (f : Table K (h+m)) :
    (∀ a b, high h m a b f = 0) ↔
    (∀ i, 2^m ≤ number (h+m) i → f i = 0) := by
  constructor
  · intro van i hi
    obtain ⟨j,k,eq⟩ := split_index h m i
    rw [eq,index_number] at hi
    have nz : number h k ≠ 0 := by
      intro z
      rw [z,Nat.mul_zero,Nat.add_zero] at hi
      exact Nat.not_le_of_lt (bounded m j) hi
    have test := van (vertex m j) (vertex h k)
    rw [high,at_vertex,at_vertex,exceptZero,if_neg nz] at test
    rw [eq]
    exact test
  · intro coeff a b
    have each (j : Bits m) : exceptZero h (fun k => f (plus h m j k)) = (fun _ => 0) := by
      funext k
      unfold exceptZero
      split
      · rfl
      · rename_i nk
        apply coeff
        rw [index_number]
        have mul := Nat.mul_le_mul_left (2^m) (show 1 ≤ number h k by omega)
        rw [Nat.mul_one] at mul
        omega
    simp only [high,each,mle_zero]

/-- The entire family of high-kernel dot products characterizes the
    wallet's 131,072-coefficient bound for any full-domain leaf vector. -/
theorem wallet_degree (c : Coset K 23) (y : Table K 23) :
    (∀ (a : Vec K 17) (b : Vec K 6), dot 23 y (fun i =>
      let u := roots 23 c.back c.undo i
      c.scale * (product u 17 1 a * (product u 6 (2^17) b - zeroWeight 6 b))) = 0) ↔
    (∀ i, 2^17 ≤ number 23 i → recover c y i = 0) := by
  have eq := high_transpose 6 17 c y
  exact Iff.trans
    (show _ ↔ ∀ a b, high 6 17 a b (recover c y) = 0 from
      ⟨fun v a b => (eq a b).symm.trans (v a b), fun v a b => (eq a b).trans (v a b)⟩)
    (degree 6 17 (recover c y))

/-- One oracle's contribution to a common terminal functional.
    Any external weight may multiply the high-coordinate test. -/
theorem joint (c : Coset K 23) (y : Table K 23) (t : Vec K 15)
    (s₁ s₂ s₃ w : K) (a : Vec K 17) (b : Vec K 6) :
    dot 23 y (fun i =>
      let u := roots 23 c.back c.undo i
      c.scale * ((s₁*u+s₂*u^2+s₃*u^3) * product u 15 4 t) +
      w * (c.scale * (product u 17 1 a * (product u 6 (2^17) b - zeroWeight 6 b)))) =
      masked 6 15 t s₁ s₂ s₃ (recover c y) + w * high 6 17 a b (recover c y) := by
  dsimp only
  rw [dot_add,dot_scale 23 y _ w]
  congr 1
  · exact low_transpose 6 15 c y t s₁ s₂ s₃
  · exact congrArg (w * ·) (high_transpose 6 17 c y a b)

#print axioms joint
#print axioms degree
#print axioms wallet_degree
#print axioms product_geometric
#print axioms index_number
#print axioms exceptZero_mle
#print axioms inverse_point
#print axioms low_transpose
#print axioms high_transpose
#print axioms wallet
end RankTwo.Transpose.FullDomain
