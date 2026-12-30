import Fastpq.Algebra

/-! Fixed-size certificates for the Rust inverse radix-two FRI fold. Each
butterfly expression reads just its two source positions from the preceding
width. Expanding it symbolically certifies the signed twiddle attached to
every input, independently of all field values. -/
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn new(arity:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_canonical(
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(

namespace Fastpq.Butterfly
open Lean.Grind
open Sumeragi.Availability.Interpolation (evaluate interpolate recoversAny)
open Fastpq.Algebra (Terminal.Domain)
attribute [local instance] Semiring.natCast

inductive Arity | two | four | eight | sixteen

def Arity.bits : Arity → Nat
  | .two => 1 | .four => 2 | .eight => 3 | .sixteen => 4

def Arity.size (a : Arity) : Nat := 2^a.bits

private def reverseBits : Nat → Nat → Nat
  | 0, _ => 0
  | n+1, i => (i%2)*2^n + reverseBits n (i/2)

private inductive Expr
  | input (index : Nat)
  | pair (subtract : Bool) (power : Nat) (left right : Expr)

/-- A target index chooses its width-sized chunk and its position in the
left or right half. The twiddle index is the position times n / width. -/
private def circuit (a : Arity) : Nat → Nat → Expr
  | 0, i => .input (reverseBits a.bits i)
  | stage+1, i =>
    let half := 2^stage
    let width := 2*half
    let j := i%half
    let left := i/width*width + j
    .pair (decide (half ≤ i%width)) (j*(a.size/width))
      (circuit a stage left) (circuit a stage (left+half))

variable {F : Type} [Field F]

/-- The base-field twiddle array starts at one and uses one multiplication per entry. -/
def twiddle (z : F) : Nat → F
  | 0 => 1
  | k+1 => twiddle z k * z

private theorem twiddle_eq (z : F) (k : Nat) : twiddle z k = z^k := by
  induction k <;> simp_all [twiddle, Semiring.pow_zero, Semiring.pow_succ]

private def run (z : F) (v : Nat → F) : Expr → F
  | .input i => v i
  | .pair sub power l r =>
    let odd := run z v r * twiddle z power
    if sub then run z v l - odd else run z v l + odd

/-- Unnormalized output in coefficient order after the last butterfly width. -/
def coefficient (a : Arity) (z : F) (v : Nat → F) (k : Nat) : F :=
  run z v (circuit a a.bits k)

private abbrev Term := Nat × Nat

private def shift (k : Nat) (t : Term) : Term := (t.1, t.2+k)

private def terms (half : Nat) : Expr → List Term
  | .input i => [(i,0)]
  | .pair sub power l r =>
    terms half l ++ (terms half r).map (shift (power + if sub then half else 0))

private def value (z : F) (v : Nat → F) (t : Term) : F := v t.1 * z^t.2

private theorem sum_append (l r : List F) : (l++r).sum = l.sum+r.sum := by
  induction l with
  | nil => simp [AddCommMonoid.zero_add]
  | cons x l ih => simp [ih, AddCommMonoid.add_assoc]

private theorem sum_shift (ts : List Term) (k : Nat) (z : F) (v : Nat → F) :
    ((ts.map (shift k)).map (value z v)).sum = (ts.map (value z v)).sum*z^k := by
  induction ts with
  | nil => simp [Semiring.zero_mul]
  | cons x xs ih =>
    simp only [List.map_cons, List.sum_cons, ih]
    unfold value shift
    rw [Semiring.pow_add]
    grind

private theorem expansion (half : Nat) (z : F) (v : Nat → F) (h : z^half = -1) (e : Expr) :
    run z v e = ((terms half e).map (value z v)).sum := by
  induction e with
  | input i => simp [run, terms, value, Semiring.pow_zero, Semiring.mul_one, AddCommMonoid.add_zero]
  | pair sub p l r hl hr =>
    simp only [run, terms, List.map_append, sum_append, sum_shift, twiddle_eq, hl, hr]
    cases sub <;> simp [Semiring.pow_add, h] <;> grind

/-- Kernel-evaluated certificates check every matrix row, including the bit
permutation. Each input appears exactly once with the inverse DFT exponent. -/
private def certificate (a : Arity) : Bool :=
  (List.range a.size).all fun k =>
    let row := terms (a.size/2) (circuit a a.bits k)
    decide ((row.map Prod.fst).Perm (List.range a.size)) &&
      row.all (fun t => t.2 % a.size == (t.1*k) % a.size)

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
private theorem certified (a : Arity) : certificate a = true := by cases a <;> decide

private theorem powPow (z : F) (m n : Nat) : (z^m)^n = z^(m*n) := by
  induction n with
  | zero => simp [Semiring.pow_zero]
  | succ n ih => rw [Semiring.pow_succ, ih, Nat.mul_succ, Semiring.pow_add]

private theorem periodic {n : Nat} (z : F) (h : z^n = 1) (i : Nat) : z^i = z^(i%n) := by
  calc z^i = z^(i%n+n*(i/n)) := congrArg (fun j : Nat => z^j) (Nat.mod_add_div i n).symm
       _ = _ := by rw [Semiring.pow_add, ← powPow, h, Semiring.one_pow, Semiring.mul_one]

private theorem perm_sum (l r : List F) (h : l.Perm r) : l.sum = r.sum := by
  induction h with
  | nil => rfl
  | cons _ _ ih => simp [ih]
  | swap _ _ _ => simp only [List.sum_cons]; grind
  | trans _ _ h₁ h₂ => exact h₁.trans h₂

/-- The unnormalized butterfly output equals the explicit inverse Fourier
matrix product for every input vector at all four supported arities. -/
theorem coefficient_formula (a : Arity) (z : F) (v : Nat → F) {k : Nat} (hk : k < a.size)
    (period : z^a.size = 1) (sign : z^(a.size/2) = -1) :
    coefficient a z v k = ((List.range a.size).map (fun i => v i*(z^k)^i)).sum := by
  have cert := List.all_eq_true.mp (certified a) k (List.mem_range.mpr hk)
  simp only [Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true, beq_iff_eq] at cert
  let row := terms (a.size/2) (circuit a a.bits k)
  let f := fun i => v i * (z^k)^i
  have same : row.map (value z v) = (row.map Prod.fst).map f := by
    rw [List.map_map]
    apply List.map_congr_left
    intro t ht
    change v t.1 * z^t.2 = v t.1 * (z^k)^t.1
    rw [powPow, Nat.mul_comm k, periodic z period t.2, cert.2 t ht, ← periodic]
    exact period
  exact (expansion _ _ _ sign _).trans ((congrArg List.sum same).trans
    (perm_sum _ _ (cert.1.map f)))

end Fastpq.Butterfly
