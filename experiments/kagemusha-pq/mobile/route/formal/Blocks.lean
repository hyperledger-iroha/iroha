import Direct

/-!
Algebra of verify.rs. All scalars are embedded into a common field.
The first twenty axes use powers of a single point. The last two
select the masked sides and source. The calculation only needs two
weight tables, each of size 2^10 at the deployed experimental shape.
-/
namespace Gap.Blocks
open Lean.Grind
variable {K : Type} [Field K]

/-- Monomial indexed by the chosen low bits, in little-endian order.
    The second group of axes starts at stride 2^10. -/
def productAt (t : K) (stride : Nat) : Nat → Nat → K
  | 0, _ => 1
  | k+1, j =>
    if j < 2^k then productAt t stride k j
    else productAt t stride k (j-2^k) * t^(stride*2^k)

theorem productAt_eq (t : K) (stride bits j : Nat) (h : j < 2^bits) :
    productAt t stride bits j = t^(stride*j) := by
  induction bits generalizing j with
  | zero =>
    rw [Nat.pow_zero] at h
    rw [productAt,show j = 0 by omega,Nat.mul_zero,Semiring.pow_zero]
  | succ k ih =>
    rw [Nat.pow_succ] at h
    rw [productAt]
    split
    · exact ih _ (by omega)
    · rw [ih _ (by omega),← Semiring.pow_add,← Nat.mul_add,show j-2^k+2^k=j by omega]

theorem total_words (t : K) (x : Nat → K) (n : Nat) :
    ev (words x n) t = total (fun i => x i * t^i) n := by
  induction n with
  | zero => rfl
  | succ k ih => rw [words,ev,total,ih]

/-- The outer product table is used once per block and the inner
    product table is reused for all blocks. -/
def blocked (t : K) (x : Nat → K) (bits count : Nat) :=
  total (fun i => t^(2^bits*i : Nat) *
    total (fun j => productAt t 1 bits j * x (i*2^bits+j)) (2^bits)) count

theorem blocked_eq (t : K) (x : Nat → K) (bits count : Nat) :
    blocked t x bits count = ev (words x (count * 2^bits)) t := by
  rw [total_words]
  induction count with
  | zero => rw [Nat.zero_mul]; rfl
  | succ count ih =>
    rw [Nat.succ_mul,total_split]
    unfold blocked at *
    rw [total,ih,← total_scaled]
    have e : total (fun j => t^(2^bits*count : Nat) *
        (productAt t 1 bits j * x (count*2^bits+j))) (2^bits) =
        total (fun j => x (count*2^bits+j) * t^(count*2^bits+j : Nat)) (2^bits) := by
      apply total_congr
      intro i hi
      rw [productAt_eq _ _ _ _ hi,Nat.one_mul,Semiring.pow_add,Nat.mul_comm count]
      grind
    rw [e]
    grind

def tensor (t : K) (x : Nat → K) (lo hi : Nat) :=
  total (fun i => productAt t (2^lo) hi i *
    total (fun j => productAt t 1 lo j * x (i*2^lo+j)) (2^lo)) (2^hi)

theorem tensor_eq (t : K) (x : Nat → K) (lo hi : Nat) :
    tensor t x lo hi = ev (words x (2^(hi+lo))) t := by
  rw [Nat.pow_add,← blocked_eq]
  unfold tensor blocked
  apply total_congr
  intro i h
  rw [productAt_eq _ _ _ _ h]

/-- Four selector positions in low-to-high order, with the position
    of weight a*b identically zero. -/
def read (l x r point u v : Nat → K) (t : K) :=
  let n := 2^20
  let a := t * sparse point t 20
  let b := t * t^(n : Nat)
  let low := tensor t l 2 0 - tensor t u 10 10
  let high := tensor t r 2 0 - tensor t v 10 10
  low + b * high + a * tensor t x 10 10

theorem equivalence (l x r point u v : Nat → K) (y t : K) :
    read l x r point u v t = t^(2^20 : Nat) * y ↔
    Direct.passes l x r (chi point 20) (2^20)
      (words u (2^20)) (words v (2^20)) y t := by
  unfold read Direct.passes
  rw [sparse_eq point t 20]
  simp only [tensor_eq,Semiring.pow_succ]
  change (ev (words l 4) t - ev (words u (2^20)) t +
    (t * t^(2^20 : Nat)) * (ev (words r 4) t - ev (words v (2^20)) t) +
    (t * sparse point t 20) * ev (words x (2^20)) t = t^(2^20 : Nat)*y) ↔ _
  constructor <;> intro h <;> grind

end Gap.Blocks
#print axioms Gap.Blocks.productAt_eq
#print axioms Gap.Blocks.blocked_eq
#print axioms Gap.Blocks.tensor_eq
#print axioms Gap.Blocks.equivalence
