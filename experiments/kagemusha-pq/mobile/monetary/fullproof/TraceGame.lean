import WireGame

/-!
Composition of the coefficient, address, weighted rounds and the terminal
wire challenges. The very last affine comparison is assumed exact.
An abort can only decrease the count. The conditioned bound allows
independently sampling from the field minus {0,1} at every step.
-/
namespace TraceGame
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open RoundCount (over)
open GateRows (Rows)
open WireGame (Plan)
open scoped Classical

theorem sum {A : Type} (s : List A) (f g : A → Nat) (c u v : Nat)
    (each : ∀ i, f i * c ≤ u + g i * v) :
    over f s * c ≤ s.length*u + over g s * v := by
  induction s with
  | nil => simp [over]
  | cons i is ih =>
    rw [over,over,List.length_cons,Nat.succ_mul,Nat.add_mul,Nat.add_mul]
    have := each i
    omega

abbrev Session (K : Type) (n w : Nat) := K → Vec K n → Plan K w n

variable {K : Type} [Field K] (d : Alphabet K) {n w : Nat}
  (f : Rows K n) (p : Session K n w)

def residual (t : K) (b : Vec K n) := mle n (GateRows.table n f t) b

noncomputable def wins (t : K) (b : Vec K n) :=
  WireGame.wins d n (p t b) (residual f t b)

noncomputable def total :=
  over (fun t => over (wins d f p t) (grid d n)) d.elems

def Consistent (D : Nat) := ∀ t b,
  WireGame.Valid D n b (p t b) (residual f t b)

theorem block (D : Nat) (consistent : Consistent f p D) (t : K) :
    over (wins d f p t) (grid d n) * q d ≤
      q d^n * ((D*n+1)*q d^(n+w)) + zerosOn d n (GateRows.table n f t) * q d^(n+w+1) := by
  let zero := fun b => decide (residual f t b = 0)
  have slot (b : Vec K n) : wins d f p t b * q d ≤
      (D*n+1)*q d^(n+w) + (if zero b then 1 else 0)*q d^(n+w+1) := by
    by_cases h : residual f t b = 0
    · simp only [zero,h,decide_true,if_true,Nat.one_mul]
      rw [Nat.pow_succ]
      exact Nat.le_trans (Nat.mul_le_mul_right _ (WireGame.all d n (p t b) _))
        (Nat.le_add_left _ _)
    · simp only [zero,decide_eq_true_eq,h,if_false,Nat.zero_mul,Nat.add_zero]
      exact WireGame.rounds d D n b (p t b) _ (consistent t b) h
  have a := GateRows.branch (grid d n) _ _ _ _ _ slot
  rw [grid_size] at a
  exact a

/-- One batching draw, n address draws, n adaptive rounds, w wire draws. -/
theorem adaptive (L D : Nat) (i : Bits n)
    (cap : (f i).length ≤ L+1) (bad : ∃ a ∈ f i, a ≠ 0)
    (consistent : Consistent f p D) :
    total d f p * q d ≤ ((D*n+1)+(n+L))*q d^(n+1+(n+w)) := by
  have h := sum d.elems (fun t => over (wins d f p t) (grid d n))
    (fun t => zerosOn d n (GateRows.table n f t)) (q d)
    (q d^n * ((D*n+1)*q d^(n+w))) (q d^(n+w+1)) (block d f p D consistent)
  change total d f p * q d ≤
    q d * (q d^n * ((D*n+1)*q d^(n+w))) +
      GateRows.zeroCount d n f * q d^(n+w+1) at h
  have part := Nat.mul_le_mul_right (q d^(n+w)) (GateRows.initial d n L f i cap bad)
  rw [Nat.mul_assoc,Nat.mul_assoc (n+L),←Nat.pow_add,←Nat.pow_succ'] at part
  rw [Nat.add_mul]
  apply Nat.le_trans h
  apply Nat.add_le_add _ part
  rw [←Nat.mul_assoc (q d),←Nat.pow_succ',Nat.mul_left_comm,←Nat.pow_add]
  exact Nat.le_refl _

/-- The leading power on the first coefficient is zero. A gate with
41 residuals has highest exponent 40, regardless of its wire count. -/
theorem full (rows : Rows K 15) (plan : Session K 15 53) (i : Bits 15)
    (cap : (rows i).length ≤ 41) (bad : ∃ a ∈ rows i, a ≠ 0)
    (consistent : Consistent rows plan 8) :
    total d rows plan * q d ≤ 176*q d^84 :=
  adaptive d rows plan 40 8 i cap bad consistent

theorem conservative (rows : Rows K 15) (plan : Session K 15 53) (i : Bits 15)
    (cap : (rows i).length ≤ 64) (bad : ∃ a ∈ rows i, a ≠ 0)
    (consistent : Consistent rows plan 8) :
    total d rows plan * q d ≤ 199*q d^84 :=
  adaptive d rows plan 63 8 i cap bad consistent

def order : Nat := (0xffffffff00000001)^2
theorem guards :
    2 < order ∧ 176*order^84 ≤ 177*(order-2)^84 ∧
      199*order^84 ≤ 200*(order-2)^84 := by decide +kernel

#print axioms block
#print axioms adaptive
#print axioms full
#print axioms conservative
#print axioms guards
end TraceGame
