import Std

/-!
Exact word counts for protocols whose arity-a stages transmit the 2(a-1)
non-central Laurent coefficients over the extension field. A second
schedule may transmit a-1 in stages where public weights are proportional.
The counts do not include a binding mechanism, hiding or transport.
-/
namespace FoldCost

def slots : Nat := 4*14847835806 + 84*2^23 + 136
def capacity : List Nat → Nat
  | [] => 1
  | a::rest => a * capacity rest

def units : List Nat → Nat
  | [] => 0
  | a::rest => a-1 + units rest

theorem perArity (a : Nat) : a ≤ 2^(a-1) := by
  induction a with
  | zero => decide
  | succ a ih =>
    by_cases h : a=0
    · subst a
      decide
    · rw [Nat.succ_sub_one,show a=Nat.succ (a-1) by omega,Nat.pow_succ]
      omega

/-- Arbitrary arities, including heterogeneous schedules and padding.
Capacity never beats a binary schedule at the same charge. -/
theorem mixed (s : List Nat) : capacity s ≤ 2^(units s) := by
  induction s with
  | nil => decide
  | cons a s ih =>
    rw [capacity,units,Nat.pow_add]
    exact Nat.mul_le_mul (perArity a) ih

def tails (n d : Nat) := (n + 2^d - 1) / 2^d

theorem minTail (n d m : Nat) (fit : n ≤ 2^d*m) : tails n d ≤ m := by
  have nz : 0 < 2^d := Nat.pow_pos (by decide)
  unfold tails
  apply Nat.le_of_lt_succ
  apply (Nat.div_lt_iff_lt_mul nz).mpr
  rw [Nat.succ_mul,Nat.mul_comm m]
  omega

def lower (n k : Nat) : Prop :=
  ∀ d : Fin k, k ≤ 2*d.val + tails n d.val

instance (n k : Nat) : Decidable (lower n k) := by unfold lower; infer_instance

theorem envelope (n k : Nat) (check : lower n k) (s : List Nat) (m : Nat)
    (fit : n ≤ capacity s * m) : k ≤ 2*units s + m := by
  by_cases h : units s < k
  · have a := minTail n (units s) m (Nat.le_trans fit (Nat.mul_le_mul_right _ (mixed s)))
    exact Nat.le_trans (check ⟨_,h⟩) (Nat.add_le_add_left a _)
  · omega

theorem words : slots = 60095986432 ∧ slots/2 = 30047993216 := by decide
theorem scans : lower slots 72 ∧ lower (slots/2) 70 ∧ lower 6782976 46 ∧
    lower 10 7 ∧ lower 13 8 ∧ lower 15 8 ∧ lower 16 8 := by decide +kernel

/-- Even assuming two base words per slot, free commitment handling,
one terminal scalar recovered for free and zero overhead, this schedule
already exceeds the 680-byte remainder. -/
theorem full (s : List Nat) (m : Nat) (fit : slots/2 ≤ capacity s * m) :
    1104 ≤ 16*(2*units s + m - 1) := by
  have h := envelope _ _ scans.2.1 s m fit
  omega

theorem unpaired (s : List Nat) (m : Nat) (fit : slots ≤ capacity s * m) :
    1152 ≤ 16*(2*units s + m) := by
  have h := envelope _ _ scans.1 s m fit
  omega

theorem original (s : List Nat) (m : Nat) (fit : 6782976 ≤ capacity s * m) :
    720 ≤ 16*(2*units s + m - 1) := by
  have h := envelope _ _ scans.2.2.1 s m fit
  omega

/-- One-word proportional axes must replace at least 27 units of
two-word folds if one terminal word can be determined at no cost. -/
theorem savings (a b : List Nat) (m : Nat)
    (fit : slots/2 ≤ capacity (a++b) * m)
    (bill : 16*(units a + 2*units b + m - 1) ≤ 680) : 27 ≤ units a := by
  have same : units (a++b) = units a + units b := by
    clear fit bill
    induction a with
    | nil => simp [units]
    | cons x a ih =>
      simp only [List.cons_append,units]
      rw [ih,Nat.add_assoc]
  have h := full _ m fit
  rw [same] at h
  omega

/-- At the exact 33-axis profile, ten private columns plus up to six
more columns fit a 16-slot suffix. A generic three-axis schedule then
has two terminal values. The counts exclude all authentication. -/
theorem exampleWidths :
    slots ≤ 2^34*4 ∧ 2*34+4 = 72 ∧
    slots/2 ≤ 2^33*4 ∧ 2*33+4 = 70 ∧
    6782976 ≤ 2^21*4 ∧ 2*21+4 = 46 ∧
    10 ≤ 2^2*3 ∧ 16*(33+2*2+3-1) = 624 ∧
    16 ≤ 2^3*2 ∧ 16*(33+2*3+2-1) = 640 ∧
    680 - 16*(33+2*3+2) = 24 := by decide

#print axioms mixed
#print axioms scans
#print axioms full
#print axioms unpaired
#print axioms original
#print axioms savings
#print axioms exampleWidths
end FoldCost
