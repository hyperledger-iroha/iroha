import EdgePull
import Tensor

/-!
Computing the transpose by unit evaluation and recovering its public
offset without enumerating a whole address class.
-/
namespace ProbePull
open Lean.Grind AffinePull
variable {K I : Type} [Field K]

theorem offset (d : Domain I) (a : Form I K) : eval d a (fun _ => 0) = a.c := by
  simp only [eval,dot,Semiring.mul_zero,sum_zero,Semiring.add_zero]

variable [DecidableEq I]

theorem basis (d : Domain I) (a : Form I K) (j : I) :
    eval d a (atKey j 1) - eval d a (fun _ => 0) = a.w j := by
  have h : (fun i => a.w i * atKey j (1:K) i) = atKey j (a.w j) := by
    funext i
    by_cases e : i=j <;> simp [atKey,e,Semiring.mul_one,Semiring.mul_zero]
  rw [offset,eval,dot,h,sum_single _ d.once,if_pos (d.all j)]
  grind

theorem probe (d : Domain I) (p : List (Op I K)) (j : I) (out : Form I K) :
    run d p (atKey j 1) out - run d p (fun _ => 0) out = (pull p out).w j := by
  rw [← pullRun,← pullRun,basis]

section
open Setup

/-- Every bit contributes one when summing its two branches. -/
theorem mass (n : Nat) (r : Vec K n) : total n (chi n r) = 1 := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,r⟩ := r
    simp only [total,chi, Bool.false_eq_true, if_false,if_true]
    rw [total_scale,total_scale,ih]
    grind

/-- The two public factors include any leaf tag scaled by the coefficient
of the input in lane eight. Weights a and b are fixed by the class bits. -/
def weighted (n : Nat) (r e : Vec K n) (a b ca cb : K) (i : Bits n) :=
  a * (chi n r i * chi n e i) * ca + b * chi n r i * cb

theorem aggregate (n : Nat) (r e : Vec K n) (a b ca cb : K) :
    total n (weighted n r e a b ca cb) = a * eqPoint n r e * ca + b * cb := by
  have h : weighted n r e a b ca cb = fun i =>
      (a*ca) * (chi n r i * chi n e i) + (b*cb) * chi n r i := by
    funext i
    unfold weighted
    grind
  have dotval := mle_chi n r e
  unfold mle Setup.dot at dotval
  rw [h,total_add,total_scale,total_scale,mass,dotval]
  grind

/-- Remove the unused zero address of an internal class. -/
theorem heap (r e : Vec K 23) (a b ca cb : K) (z : Bits 23) :
    total 23 (weighted 23 r e a b ca cb) - weighted 23 r e a b ca cb z =
      (a * eqPoint 23 r e - a * chi 23 r z * chi 23 e z) * ca +
      (b - b * chi 23 r z) * cb := by
  rw [aggregate]
  unfold weighted
  grind

end
#print axioms basis
#print axioms probe
#print axioms aggregate
#print axioms heap
end ProbePull
