import GateRows

/-!
Interactive continuation from one fixed discrepancy. The last gate and both
wire vectors are fixed before the independent wire mixture. The decision
uses exact access to the same padded wire vector and the same mask.
-/
namespace WireGame
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount
open RoundCount (over)
open scoped Classical

structure Last (K : Type) (w : Nat) where
  gate : Vec K w → K
  actual : Vec K w
  claimed : Vec K w

inductive Plan (K : Type) (w : Nat) : Nat → Type
| finish : Last K w → Plan K w 0
| ask {n : Nat} : List K → (K → Plan K w n) → Plan K w (n+1)

variable {K : Type} [Field K] {w : Nat}

/-- If z is the true masked residual minus the current verifier claim,
the verifier can use the claimed wires in the nonlinear gate and put
all disagreements in a single affine read. -/
def shifted (l : Last K w) (z : K) := z + l.gate l.claimed - l.gate l.actual

theorem finalEquation (l : Last K w) (mask state : K) (r : Vec K w) :
    JointQuery.equation w (shifted l (l.gate l.actual + mask - state))
      l.actual l.claimed r ↔
    mask + JointQuery.linear w l.actual r =
      state - l.gate l.claimed + JointQuery.linear w l.claimed r := by
  unfold JointQuery.equation shifted
  grind

/-- At an internal node p is the difference of the honest and sent
coefficient vectors. The verifier forces the weighted endpoint equation. -/
def Valid (D : Nat) :
    (n : Nat) → Vec K n → Plan K w n → K → Prop
| 0, _, .finish _, _ => True
| n+1, (b,v), .ask p rest, z =>
    p.length ≤ D+1 ∧ z = (1-b)*horner 0 p + b*horner 1 p ∧
    ∀ x, Valid D n v (rest x) (horner x p)

variable (d : Alphabet K)

noncomputable def wins : (n : Nat) → Plan K w n → K → Nat
| 0, .finish l, z => JointQuery.matchesAt d w (shifted l z) l.actual l.claimed
| n+1, .ask p rest, _ =>
    over (fun x => wins n (rest x) (horner x p)) d.elems

/-- One final scalar equation, independent of the number of wire values. -/
theorem last (l : Last K w) (z : K) (nz : z ≠ 0) :
    wins d 0 (.finish l) z * q d ≤ q d ^ w := by
  rw [wins]
  apply JointQuery.bound
  by_cases eq : l.actual = l.claimed
  · left
    unfold shifted
    rw [eq]
    grind
  · exact Or.inr eq

omit [Field K] in
theorem bound {A : Type} (s : List A) (f : A → Nat) (m : Nat)
    (h : ∀ x, f x ≤ m) : over f s ≤ s.length * m := by
  induction s with
  | nil => simp [over]
  | cons x l ih =>
    rw [over,List.length_cons,Nat.succ_mul,Nat.add_comm (l.length*m)]
    exact Nat.add_le_add (h x) ih

theorem all (n : Nat) (p : Plan K w n) (z : K) :
    wins d n p z ≤ q d ^ (n+w) := by
  induction n generalizing z with
  | zero =>
    cases p
    rw [wins,JointQuery.matchesAt,Nat.zero_add,←grid_size]
    exact List.countP_le_length
  | succ n ih =>
    cases p with
    | ask a rest =>
      rw [wins,Nat.succ_add,Nat.pow_succ']
      exact bound d.elems _ _ (fun x => ih (rest x) _)

/-- Each adaptive degree-D round contributes D roots and the last
mixture contributes just one degree. -/
theorem rounds (D n : Nat) (beta : Vec K n) (p : Plan K w n) (z : K)
    (valid : Valid D n beta p z) (nz : z ≠ 0) :
    wins d n p z * q d ≤ (D*n+1)*q d^(n+w) := by
  induction n generalizing z with
  | zero =>
    cases p with
    | finish l =>
      rw [Nat.mul_zero,Nat.zero_add,Nat.one_mul,Nat.zero_add]
      exact last d l z nz
  | succ n ih =>
    obtain ⟨b,v⟩ := beta
    cases p with
    | ask a rest =>
      rw [Valid] at valid
      obtain ⟨cap,eq,next⟩ := valid
      let f := fun x => wins d n (rest x) (horner x a)
      let fail := fun x => decide (horner x a = 0)
      have col (x : K) : f x * q d ≤ (D*n+1)*q d^(n+w) +
          (if fail x then 1 else 0)*q d^(n+w+1) := by
        by_cases ax : horner x a = 0
        · simp only [fail,ax,decide_true,if_true,Nat.one_mul]
          have hh : f x ≤ q d ^ (n+w) := all d n (rest x) _
          rw [Nat.pow_succ]
          exact Nat.le_trans (Nat.mul_le_mul_right _ hh) (Nat.le_add_left _ _)
        · simp only [fail,decide_eq_true_eq,ax,if_false,Nat.zero_mul,Nat.add_zero]
          exact ih v (rest x) _ (next x) ax
      rw [eq] at nz
      have h := GateRows.branch d.elems f fail _ _ _ col
      have few : d.elems.countP fail ≤ D :=
        GateRows.roots d.elems d.once D a cap (GateRows.incoming a b nz)
      rw [wins]
      apply Nat.le_trans h
      apply Nat.le_trans (Nat.add_le_add_left
        (Nat.mul_le_mul_right (q d^(n+w+1)) few) _)
      change q d*((D*n+1)*q d^(n+w)) + D*q d^(n+w+1) ≤ _
      rw [Nat.mul_left_comm,← Nat.pow_succ',Nat.succ_add,
        ← Nat.add_mul,Nat.mul_succ,Nat.add_right_comm (D*n) 1]
      exact Nat.le_refl _

#print axioms finalEquation
#print axioms last
#print axioms rounds
end WireGame
