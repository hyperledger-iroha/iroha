import Transpose

/-!
In leaf order the two least significant address bits become the two
highest bits of the exponent. A block of four leaves therefore has
one shared fourth power. The three positional weights in the Rust
loop can all use that shared product.
-/
namespace RankTwo.Transpose
open Setup Lean.Grind RankTwo.Rows
variable {K : Type u} [Field K]

/-- The first address digit contributes the highest bit of the exponent. -/
def reversed : (n : Nat) → Bits n → Nat
  | 0, _ => 0
  | n+1, (b,t) => (if b then 2^n else 0) + reversed n t

private theorem append_sum (f : Nat → K) (n m : Nat) :
    partialSum f (n+m) = partialSum f n + partialSum (fun i => f (n+i)) m := by
  induction m with
  | zero => simp only [Nat.add_zero,partialSum]; grind
  | succ m ih =>
    rw [Nat.add_succ,partialSum,ih,partialSum]
    grind

/-- Simultaneously permuting both factors in a dot product preserves its sum. -/
theorem total_reversed (n : Nat) (f : Nat → K) :
    total n (fun i => f (reversed n i)) = total n (fun i => f (number n i)) := by
  rw [enumerate]
  induction n generalizing f with
  | zero => simp only [total,reversed,partialSum]; grind
  | succ n ih =>
    rw [Nat.pow_succ, Nat.mul_two, append_sum]
    simp only [total,reversed,Bool.false_eq_true,if_false,if_true,Nat.zero_add]
    rw [ih f,ih (fun i => f (2^n+i))]

/-- For inverse-transform rows, use the inverse shift and inverse root. -/
def roots (n : Nat) (start step : K) : Table K n :=
  fun i => start * step ^ reversed n i

/-- First leaf of the aligned four-leaf chunk containing the input leaf. -/
def headOf (n : Nat) (i : Bits (n+2)) : Bits (n+2) := (false,false,i.2.2)

theorem fourth (n : Nat) (start step : K) (period : step^(2^(n+2)) = 1)
    (i : Bits (n+2)) :
    (roots (n+2) start step i)^4 = (roots (n+2) start step (headOf n i))^4 := by
  have expand (j : Nat) : (start * step^j)^4 = start^4 * step^(4*j) := by
    rw [show 4*j = j+j+j+j by omega,Semiring.pow_add,Semiring.pow_add,Semiring.pow_add]
    grind
  have cycle (t : Nat) : step^(2^(n+2)+t) = step^t := by
    rw [Semiring.pow_add,period]
    grind
  obtain ⟨a,b,t⟩ := i
  let d := 2^(n+2)
  have eq (k : Nat) : 4 * (2^n+k) = d + 4*k := by
    unfold d
    rw [Nat.pow_succ,Nat.pow_succ]
    omega
  have eq' (k : Nat) : 4 * (2^(n+1)+k) = d + (d + 4*k) := by
    unfold d
    rw [Nat.pow_succ 2 (n+1)]
    omega
  cases a <;> cases b <;>
    simp only [roots,headOf,expand,reversed,Bool.false_eq_true,if_true,if_false,Nat.zero_add,
      eq,eq',d,cycle]

/-- The three successive multiplications in anchor.rs. -/
def chunkWeights (n : Nat) (u : Table K (n+2)) (scale : K) (r : Vec K n)
    (i : Bits (n+2)) : Table K 2 :=
  let v := accumulate n ((u (headOf n i))^4) scale r
  let first := v * u i
  let second := first * u i
  lanes first second (second * u i)

theorem chunk_match (n : Nat) (start step scale : K) (r : Vec K n)
    (period : step^(2^(n+2)) = 1) (i : Bits (n+2)) :
    let u := roots (n+2) start step
    chunkWeights n u scale r i =
      lanes (dual n u scale r (true,false,()) i)
            (dual n u scale r (false,true,()) i)
            (dual n u scale r (true,true,()) i) := by
  dsimp only
  unfold chunkWeights dual
  rw [fourth n start step period i]
  simp only [number,Bool.false_eq_true,if_false,if_true]
  congr 1 <;> grind

/-- Compute only the three non-blind lanes as in check_phase. -/
theorem chunk_transpose (n : Nat) (value coeff : Table K (n+2))
    (start step scale : K) (r : Vec K n) (period : step^(2^(n+2)) = 1)
    (inv : ∀ j : Bits (n+2), total (n+2)
      (fun i => value i * (scale * (roots (n+2) start step i)^number (n+2) j)) = coeff j)
    (s₁ s₂ s₃ : K) :
    total 2 (fun l => lanes s₁ s₂ s₃ l * dot (n+2) value
      (fun i => chunkWeights n (roots (n+2) start step) scale r i l)) =
    total 2 (fun l => lanes s₁ s₂ s₃ l * mle n (column n coeff l) r) := by
  rw [← transpose n value (roots (n+2) start step) coeff scale r inv]
  congr 1
  funext ⟨a,b,t⟩
  cases t
  cases a <;> cases b <;>
    simp only [chunk_match n start step scale r period,lanes,Semiring.zero_mul]

#print axioms total_reversed
#print axioms fourth
#print axioms chunk_match
#print axioms chunk_transpose
end RankTwo.Transpose
