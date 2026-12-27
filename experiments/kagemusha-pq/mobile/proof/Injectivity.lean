import Wallet

/-!
Compare the formal coefficient arrays of two tables directly.
The dimensions and the common validity condition are explicit.
-/
namespace Joint
open Lean.Grind Terminal Terminal.Columns
variable {F : Type u} [Field F] {n : Nat}

theorem squarePow_spec (z : F) (t : Nat) : squarePow z t = z^(2^t) := by
  induction t generalizing z with
  | zero =>
    rw [squarePow, Nat.pow_zero, Semiring.pow_succ, Semiring.pow_zero]
    grind
  | succ t ih =>
    rw [squarePow, ih, ← double_pow, Nat.pow_succ, Nat.mul_comm 2 (2^t)]

theorem convert_sub (m : Nat) (f h : Nat → F) (i : Nat) :
    convert m (fun j => f j - h j) i = convert m f i - convert m h i := by
  induction m generalizing f h i with
  | zero => rfl
  | succ m ih =>
    rw [convert, convert, convert]
    split
    · exact ih _ _ _
    · have e : (fun j => f (2*j+1)-h (2*j+1) - (f (2*j)-h (2*j))) =
          (fun j => (f (2*j+1)-f (2*j)) - (h (2*j+1)-h (2*j))) := by
        funext j
        grind
      rw [e]
      exact ih _ _ _

def encoded (m : Nat) (p : Table F n) (k i : Nat) :=
  convert m (fun j => coeff (p j) k) i

theorem formal_sub (m : Nat) (p q : Table F n) (k i : Nat) :
    formal m p q k i = encoded m p k i - encoded m q k i := by
  exact convert_sub m (fun j => coeff (p j) k) (fun j => coeff (q j) k) i

/-- Equality of the ordinary coefficients implies cell equality and conversely.
This holds over finite fields without assuming function equality is the same
as formal polynomial equality. -/
theorem injective (m : Nat) (p q : Table F n) :
    (∀ k, k < 2^n → ∀ i, i < 2^m → encoded m p k i = encoded m q k i) ↔
      (∀ j, j < 2^m → p j = q j) := by
  rw [← coefficient_identity]
  constructor
  · intro h k hk i hi
    rw [formal_sub, h k hk i hi]
    grind
  · intro h k hk i hi
    have d := h k hk i hi
    rw [formal_sub] at d
    grind

end Joint
