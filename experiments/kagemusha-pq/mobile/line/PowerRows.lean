import Tensor

/-!
Direct linear functional of an ascending coefficient list and a pair of
power vectors. All identities are division-free. In particular there is no
constraint on powers equal to -1 or on the relation between z and b.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

def partialSum (f : Nat → K) : Nat → K
  | 0 => 0
  | n+1 => partialSum f n + f n

theorem split (f : Nat → K) (n : Nat) :
    partialSum f (2*n) =
    partialSum (fun i => f (2*i)) n + partialSum (fun i => f (1+2*i)) n := by
  induction n with
  | zero => simp only [partialSum]; grind
  | succ n ih =>
    rw [Nat.mul_succ,partialSum,partialSum,ih]
    simp only [partialSum]
    rw [Nat.add_comm 1 (2*n)]
    grind

/-- The cube with low-bit-first indexing sums exactly the first 2^n entries. -/
theorem enumerate (n : Nat) (f : Nat → K) :
    total n (fun x => f (number n x)) = partialSum f (2^n) := by
  induction n generalizing f with
  | zero => simp only [total,number,partialSum]; grind
  | succ n ih =>
    rw [Nat.pow_succ, Nat.mul_comm (2^n), split]
    simp only [total, number, Bool.false_eq_true, if_false, if_true, Nat.zero_add]
    rw [ih (fun i => f (2*i)), ih (fun i => f (1+2*i))]

def horner (z : K) : List K → K
  | [] => 0
  | c::a => c + z * horner z a

def coeff (a : List K) (k : Nat) := a[k]?.getD 0

theorem head (n : Nat) (f : Nat → K) :
    partialSum f (n+1) = f 0 + partialSum (fun i => f (i+1)) n := by
  induction n with
  | zero => simp only [partialSum]; grind
  | succ n ih =>
    rw [partialSum, ih]
    simp only [partialSum]
    grind

theorem scaled (n : Nat) (s : K) (f : Nat → K) :
    partialSum (fun i => s * f i) n = s * partialSum f n := by
  induction n with
  | zero => simp only [partialSum]; grind
  | succ n ih => rw [partialSum,ih,partialSum]; grind

theorem list_power (n : Nat) (a : List K) (z : K) (h : a.length ≤ n) :
    partialSum (fun i => coeff a i * z^i) n = horner z a := by
  induction n generalizing a with
  | zero =>
    have e : a = [] := List.length_eq_zero_iff.mp (by omega)
    rw [e,horner,partialSum]
  | succ n ih =>
    cases a with
    | nil =>
      rw [partialSum, ih [] (by simp)]
      simp only [coeff, List.getElem?_nil, Option.getD_none]
      grind
    | cons c a =>
      rw [head,horner]
      have e : (fun i => coeff (c::a) (i+1) * z^(i+1)) =
          (fun i => z * (coeff a i * z^i)) := by
        funext i
        rw [Semiring.pow_succ, show coeff (c::a) (i+1) = coeff a i from rfl]
        grind
      rw [e, scaled, ih a (by simpa using h), show coeff (c::a) 0 = c from rfl]
      grind

def coefficients (n : Nat) (a : List K) : Table K n := fun x => coeff a (number n x)
def powers (n : Nat) (z : K) : Table K n := fun x => z ^ number n x

theorem evaluate (n : Nat) (a : List K) (z : K) (len : a.length ≤ 2^n) :
    dot n (coefficients n a) (powers n z) = horner z a := by
  unfold dot coefficients powers
  rw [enumerate n (fun i => coeff a i * z^i), list_power _ a z len]

/-- An explicit product with one factor per Boolean digit. -/
def factors : (n : Nat) → K → Table K n
  | 0, _, _ => 1
  | n+1, z, (d,x) => (if d then z else 1) * factors n (z*z) x

theorem factors_pow (n : Nat) (z : K) : factors n z = powers n z := by
  induction n generalizing z with
  | zero =>
    funext x
    simp only [factors,powers,number,Semiring.pow_zero]
  | succ n ih =>
    funext ⟨d,x⟩
    have twice (i : Nat) : z ^ (2*i) = (z*z) ^ i := by
      induction i with
      | zero => simp only [Nat.mul_zero,Semiring.pow_zero]
      | succ i hi =>
        rw [Nat.mul_succ, Semiring.pow_add, hi, Semiring.pow_succ (z*z)]
        grind
    rw [factors,ih]
    simp only [powers,number,Semiring.pow_add,twice]
    cases d <;> simp only [Bool.false_eq_true, if_false, if_true] <;> grind

def row (z b u v : K) (i : Nat) := u*z^i + v*b^i

/-- Initial state and division-free recurrence for the two public powers. -/
theorem recurrence (z b u v : K) (i : Nat) :
    row z b u v 0 = u+v ∧ row z b u v 1 = u*z+v*b ∧
    row z b u v (i+2) =
      (z+b)*row z b u v (i+1) - z*b*row z b u v i := by
  simp only [row, Semiring.pow_succ, Semiring.pow_zero]
  grind

def stream (z b u v : K) : Nat → K × K
  | 0 => (u+v, u*z+v*b)
  | n+1 =>
    let (x,y) := stream z b u v n
    (y,(z+b)*y-z*b*x)

theorem streamed (z b u v : K) (i : Nat) :
    stream z b u v i = (row z b u v i, row z b u v (i+1)) := by
  induction i with
  | zero =>
    obtain ⟨a,c,_⟩ := recurrence z b u v 0
    rw [stream,a,c]
  | succ i ih =>
    rw [stream,ih,(recurrence z b u v i).2.2]

def weight (n : Nat) (z b u v : K) : Table K n :=
  fun x => u * factors n z x + v * factors n b x

theorem streamed_weight (n : Nat) (z b u v : K) (x : Bits n) :
    weight n z b u v x = (stream z b u v (number n x)).1 := by
  rw [weight,factors_pow,factors_pow,streamed]
  rfl

theorem dot_weight (n : Nat) (a : Table K n) (z b u v : K) :
    dot n a (weight n z b u v) = u*dot n a (powers n z)+v*dot n a (powers n b) := by
  unfold weight
  rw [dot_add, dot_scale, dot_scale, factors_pow, factors_pow]

theorem list_weight (n : Nat) (a : List K) (z b u v : K) (len : a.length ≤ 2^n) :
    dot n (coefficients n a) (weight n z b u v) = u * horner z a + v * horner b a := by
  rw [dot_weight, evaluate _ a z len, evaluate _ a b len]

theorem row_mle (n : Nat) (z b u v : K) (t : Vec K n) :
    mle n (weight n z b u v) t = u * geometric n z t + v * geometric n b t := by
  unfold weight
  rw [mle_add, mle_scale, mle_scale, factors_pow, factors_pow]
  unfold powers
  rw [mle_power,mle_power]

#print axioms split
#print axioms enumerate
#print axioms head
#print axioms scaled
#print axioms list_power
#print axioms evaluate
#print axioms factors_pow
#print axioms recurrence
#print axioms streamed
#print axioms streamed_weight
#print axioms dot_weight
#print axioms list_weight
#print axioms row_mle
end RankTwo.Rows
