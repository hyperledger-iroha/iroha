import DegreeCount
import FixedLine

/-!
Weighted Boolean sumcheck with d nonconstant coefficients per round.
The functions below take separate β and r vectors. The identities hold for
all field elements, including zero and one. They require no division.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows
variable {K : Type} [Field K]

/-- Ascending degrees 1 through d. -/
def entries : (d : Nat) → Vec K d → List K
  | 0, _ => []
  | d+1, (a,t) => a :: entries d t

omit [Field K] in
theorem size (d : Nat) (p : Vec K d) : (entries d p).length = d := by
  induction d with
  | zero => rfl
  | succ d ih => cases p; simp only [entries,List.length_cons,ih]

def blend (f : K → K → K) : (d : Nat) → Vec K d → Vec K d → Vec K d
  | 0, _, _ => PUnit.unit
  | d+1, (x,t), (y,u) => (f x y, blend f d t u)

def plusP (d : Nat) (u v : Vec K d) := blend (· + ·) d u v
def minusP (d : Nat) (u v : Vec K d) := blend (· - ·) d u v

theorem evalPlus (d : Nat) (p a : Vec K d) (x : K) :
    horner x (entries d (plusP d p a)) =
    horner x (entries d p) + horner x (entries d a) := by
  unfold plusP
  induction d with
  | zero => simp only [entries, horner]; grind
  | succ d ih =>
    cases p; cases a
    simp only [blend,entries,horner,ih]
    grind

/-- Basis polynomials X^j − β have zero weighted endpoint sum. -/
def jump (d : Nat) (b : K) (p : Vec K d) (x : K) :=
  x * horner x (entries d p) - b * horner 1 (entries d p)

theorem basis (d : Nat) (b : K) (p : Vec K d) (x : K) :
    jump d b p x =
    partialSum (fun i => coeff (entries d p) i * (x^(i+1) - b)) d := by
  have h (a : List K) (n : Nat) :
      x * partialSum (fun i => coeff a i * x^i) n -
      b * partialSum (fun i => coeff a i * (1:K)^i) n =
      partialSum (fun i => coeff a i * (x^(i+1)-b)) n := by
    induction n with
    | zero => simp only [partialSum]; grind
    | succ n ih =>
      simp only [partialSum,Semiring.pow_succ x n,Semiring.one_pow]
      simp only [Semiring.one_pow] at ih
      grind
  have e := h (entries d p) d
  rw [list_power _ _ _ (Nat.le_of_eq (size d p)), list_power _ _ _ (Nat.le_of_eq (size d p))] at e
  exact e

def step (d : Nat) (b y : K) (p : Vec K d) (x : K) := y + jump d b p x

theorem endpoint (d : Nat) (b y : K) (p : Vec K d) :
    (1-b)*step d b y p 0 + b*step d b y p 1 = y := by
  unfold step jump
  grind

theorem reconstruct (d : Nat) (b y c : K) (p : Vec K d) :
    ((1-b)*c + b*(c + horner 1 (entries d p)) = y) ↔
      c = y - b * horner 1 (entries d p) := by grind

theorem carry (d : Nat) (b y z : K) (p a : Vec K d) (x : K) :
    step d b (y+z) (plusP d p a) x =
      step d b y p x + (z + jump d b a x) := by
  unfold step jump
  rw [evalPlus,evalPlus]
  grind

#print axioms size
#print axioms evalPlus
#print axioms basis
#print axioms endpoint
#print axioms reconstruct
#print axioms carry
end Weighted
