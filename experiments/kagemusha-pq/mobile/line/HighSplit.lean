import FixedLine
import LineDomain

/-!
The implementation splits a contiguous slice into its lower and upper
halves. Show that consuming the highest digit first gives the same
restriction as the even/odd specification in PowerLine.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

def axis (n : Nat) (z b t : K) :=
  z^(2^n)+t*(b^(2^n)-z^(2^n))

theorem axis_next (n : Nat) (z b t : K) :
    axis (n+1) z b t = axis n (z*z) (b*b) t := by
  unfold axis
  rw [squared_power,squared_power,Nat.pow_succ,Nat.mul_comm 2]

def highValue : Nat → (Nat → K) → K → K → K → K
  | 0, a, _, _, _ => a 0
  | n+1, a, z, b, t =>
    highValue n a z b t +
    axis n z b t * highValue n (fun i => a (2^n+i)) z b t

/-- Splitting on the lowest digit commutes with the high-half recurrence. -/
theorem low_step (n : Nat) (a : Nat → K) (z b t : K) :
    highValue (n+1) a z b t =
      highValue n (fun i => a (2*i)) (z*z) (b*b) t +
      (z+t*(b-z)) * highValue n (fun i => a (1+2*i)) (z*z) (b*b) t := by
  induction n generalizing a with
  | zero =>
    have e : axis 0 z b t = z+t*(b-z) := by unfold axis; rw [Nat.pow_zero]; grind
    change a 0 + axis 0 z b t * a 1 = a 0 + (z+t*(b-z)) * a 1
    rw [e]
  | succ n ih =>
    have even (i : Nat) : 2^(n+1) + 2*i = 2*(2^n+i) := by rw [Nat.pow_succ]; omega
    have odd (i : Nat) : 2^(n+1) + (1+2*i) = 1+2*(2^n+i) := by rw [Nat.pow_succ]; omega
    rw [highValue,ih,ih,axis_next]
    simp only [highValue,even,odd]
    grind

theorem high_dot (n : Nat) (a : Nat → K) (z b t : K) :
    highValue n a z b t = dot n (fun x => a (number n x)) (sectionWeight n z b t) := by
  induction n generalizing a z b with
  | zero =>
    change a 0 = a 0 * 1
    grind
  | succ n ih =>
    rw [low_step,section_step,ih,ih]
    simp only [number,Bool.false_eq_true,if_false,if_true,Nat.zero_add]

def highSplit : Nat → (Nat → K) → K → K → List K
  | 0, a, _, _ => [a 0]
  | n+1, a, z, b =>
    let lo := highSplit n a z b
    let hi := highSplit n (fun i => a (2^n+i)) z b
    let l := z^(2^n)
    let d := b^(2^n)-l
    addPoly (addPoly lo (scalePoly l hi)) (0 :: scalePoly d hi)

theorem high_length (n : Nat) (a : Nat → K) (z b : K) :
    (highSplit n a z b).length = n+1 := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih =>
    simp only [highSplit,length_add,scalePoly,List.length_map,List.length_cons,ih]
    omega

theorem high_value (n : Nat) (a : Nat → K) (z b t : K) :
    horner t (highSplit n a z b) = highValue n a z b t := by
  induction n generalizing a with
  | zero => simp only [highSplit,horner,highValue]; grind
  | succ n ih =>
    simp only [highSplit,horner_add,horner_scale,horner,ih]
    rw [highValue,axis]
    grind

theorem high_line (n : Nat) (a : Nat → K) (z b t : K) :
    horner t (highSplit n a z b) =
      horner t (lineCoeffs n (fun x => a (number n x)) z b) := by
  rw [high_value,high_dot,line_eval]

/-- With enough distinct field values, all n+1 coefficients agree. -/
theorem high_exact (n : Nat) (a : Nat → K) (z b : K) (points : List K)
    (len : points.length = n+1) (nd : points.Nodup) :
    highSplit n a z b = lineCoeffs n (fun x => a (number n x)) z b := by
  refine fixed_points points _ _ ?_ ?_ nd ?_
  · rw [high_length,len]
  · rw [length_line,len]
  · intro t _
    exact high_line n a z b t

#print axioms axis_next
#print axioms low_step
#print axioms high_dot
#print axioms high_length
#print axioms high_value
#print axioms high_line
#print axioms high_exact
end RankTwo.Rows
