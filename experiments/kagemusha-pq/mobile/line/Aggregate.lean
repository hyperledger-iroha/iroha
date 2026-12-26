import Tensor

/-!
The 23-variable coefficient MLE is a common-point linear combination
of the individual column MLEs. Keep the three commitment deadlines
distinct, including the third block's masks of public and empty slots.
No root or authentication relation is assumed in this arithmetic lemma.
-/
namespace Aggregate
open Setup Lean.Grind
variable {K : Type u} [Field K]

theorem total_right (n : Nat) (f : Table K n) (a : K) :
    total n (fun x => f x * a) = total n f * a := by
  calc
    _ = total n (fun x => a * f x) := by congr 1; funext x; grind
    _ = _ := by rw [total_scale]; grind

theorem exchange (m n : Nat) (f : Bits n → Table K m)
    (x : Vec K n) (y : Vec K m) :
    mle n (fun i => mle m (f i) y) x =
    mle m (fun j => mle n (fun i => f i j) x) y := by
  unfold mle dot
  calc
    _ = total n (fun i => total m (fun j => f i j * chi m y j * chi n x i)) := by
      congr 1; funext i; rw [total_right]
    _ = _ := by
      rw [total_swap]
      congr 1; funext j; rw [← total_right]; congr 1; funext i; grind

theorem zero_mle (n : Nat) (x : Vec K n) :
    mle n (fun _ => 0) x = 0 := by
  unfold mle dot
  rw [total_scale]
  grind

inductive Phase where
  | fixed | wire | product | quotient
deriving DecidableEq

def owner (j : Nat) : Phase :=
  if 47 ≤ j ∧ j < 100 ∨ 175 ≤ j ∧ j < 228 then .wire
  else if 100 ≤ j ∧ j < 110 ∨ 228 ≤ j ∧ j < 238 then .product
  else if 110 ≤ j ∧ j < 126 ∨ 128 ≤ j ∧ j < 175 ∨ 238 ≤ j ∧ j < 256 then .quotient
  else .fixed

def residual (m n : Nat) (p : Bits m → Phase) (f : Bits n → Table K m) :=
  fun i j => if p j = .fixed then 0 else f i j

def contribution (m n : Nat) (p : Bits m → Phase) (f : Bits n → Table K m)
    (x : Vec K n) (y : Vec K m) (h : Phase) :=
  mle m (fun j => if p j = h then mle n (fun i => f i j) x else 0) y

theorem three (m n : Nat) (p : Bits m → Phase) (f : Bits n → Table K m)
    (x : Vec K n) (y : Vec K m) :
    mle (m+n) (block m n (residual m n p f)) (plus m n x y) =
    contribution m n p f x y .wire + contribution m n p f x y .product +
    contribution m n p f x y .quotient := by
  unfold contribution
  rw [mle_block, exchange, ← mle_add, ← mle_add]
  congr 1
  funext j
  cases t : p j <;> simp [residual, t, zero_mle] <;> grind

def phase (j : Bits 8) := owner (number 8 j)

theorem masked_three (f : Bits 15 → Table K 8) (x : Vec K 15) (y : Vec K 8) :
    mle 23 (block 8 15 (residual 8 15 phase f)) (plus 8 15 x y) =
    contribution 8 15 phase f x y .wire + contribution 8 15 phase f x y .product +
    contribution 8 15 phase f x y .quotient := three 8 15 phase f x y

theorem width (b i : Nat) (hb : 84 ≤ b) (hi : 5 ≤ i) :
    1880 + 96 < 6 * (8*b) ∧ 91392 ≤ (2*13*i + 6) * (8*b) := by
  constructor
  · omega
  · exact Nat.mul_le_mul (show 136 ≤ 2*13*i+6 by omega) (show 672 ≤ 8*b by omega)

#print axioms masked_three
#print axioms width
end Aggregate
