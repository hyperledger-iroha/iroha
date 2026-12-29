import JointQuery
import RoundCount

/-!
One residual batching coin and n independent row weighting coins.
The table of polynomial coefficients is fixed before either draw.
-/
namespace GateRows
open Setup Lean.Grind RankTwo.Rows RankTwo.Transpose.DegreeCount
open RoundCount (over)
open scoped Classical
variable {K : Type} [Field K]

private theorem nullValue (x : K) (p : List K) (empty : ∀ a ∈ p, a = 0) :
    horner x p = 0 := by
  induction p with
  | nil => rfl
  | cons a p ih =>
    rw [List.forall_mem_cons] at empty
    rw [horner,ih empty.2,empty.1]
    grind

/-- A distinct sample list contains at most D roots of any nonzero
coefficient vector of length at most D+1, including trailing zeros. -/
theorem roots (s : List K) (nd : s.Nodup) (D : Nat) (p : List K)
    (cap : p.length ≤ D+1) (nz : ∃ a ∈ p, a ≠ 0) :
    s.countP (fun t => decide (horner t p = 0)) ≤ D := by
  let test := fun t => decide (horner t p = 0)
  let good := s.filter test
  rw [List.countP_eq_length_filter]
  change good.length ≤ D
  apply Classical.byContradiction
  intro h
  let points := good.take p.length
  have len : points.length = p.length := by
    unfold points
    rw [List.length_take,Nat.min_eq_left (by omega)]
  let zero := List.replicate p.length (0:K)
  have van (x : K) (hx : x ∈ zero) : x = 0 :=
    (List.mem_replicate.mp hx).2
  have eq : p = zero := by
    refine fixed_points points _ _ len.symm ?_ ?_ ?_
    · rw [len]; exact List.length_replicate
    · exact (nd.filter test).take
    · intro x hx
      have hg : x ∈ good := List.mem_of_mem_take hx
      rw [nullValue x zero van]
      exact of_decide_eq_true (List.mem_filter.mp hg).2
  obtain ⟨a,ha,ne⟩ := nz
  exact ne (van a (eq ▸ ha))

/-- If a nonzero incoming residual equals the prescribed linear
combination of a polynomial's endpoints, that polynomial is nonzero.
Weight beta need not differ from the two endpoints for this implication. -/
theorem incoming (p : List K) (beta : K) (nz :
    (1-beta)*horner 0 p + beta*horner 1 p ≠ 0) :
    ∃ a ∈ p, a ≠ 0 := by
  apply Classical.byContradiction
  intro h
  have all (a : K) (ha : a ∈ p) : a = 0 := by
    apply Classical.byContradiction
    intro ne
    exact h ⟨a,ha,ne⟩
  rw [nullValue 0 p all,nullValue 1 p all] at nz
  grind

theorem branch {A : Type} (l : List A) (g : A → Nat) (p : A → Bool) (a b c : Nat)
    (h : ∀ t, g t * c ≤ a + (if p t then 1 else 0) * b) :
    over g l * c ≤ l.length * a + l.countP p * b := by
  induction l with
  | nil => simp [over]
  | cons x xs ih =>
    rw [over,List.length_cons,List.countP_cons,Nat.add_mul,
        Nat.succ_mul,Nat.add_mul]
    have := h x
    omega

abbrev Rows (K : Type) (n : Nat) := Bits n → List K

def table (n : Nat) (f : Rows K n) (t : K) : Table K n :=
  fun i => horner t (f i)

variable (d : Alphabet K)
noncomputable def zeroCount (n : Nat) (f : Rows K n) :=
  over (fun t => zerosOn d n (table n f t)) d.elems

/-- A nonzero gate residual at a fixed row can vanish in the aggregate
only through the t-polynomial or the multilinear beta evaluation. -/
theorem initial (n D : Nat) (f : Rows K n) (i : Bits n)
    (cap : (f i).length ≤ D+1) (nz : ∃ a ∈ f i, a ≠ 0) :
    zeroCount d n f * q d ≤ (n+D) * q d ^ (n+1) := by
  let g := fun t => zerosOn d n (table n f t)
  let p := fun t => decide (table n f t i = 0)
  have few : d.elems.countP p ≤ D := roots d.elems d.once D (f i) cap nz
  have h (t : K) : g t * q d ≤ n * q d^n +
      (if p t then 1 else 0) * q d^(n+1) := by
    by_cases ok : table n f t i = 0
    · simp only [p,ok,decide_true,if_true,Nat.one_mul]
      have hh : g t ≤ q d ^ n := by
        rw [← grid_size]
        exact List.countP_le_length
      rw [Nat.pow_succ]
      exact Nat.le_trans (Nat.mul_le_mul_right _ hh) (Nat.le_add_left _ _)
    · simp only [p,decide_eq_true_eq,ok,if_false,Nat.zero_mul,Nat.add_zero]
      exact multilinear d n (table n f t) i ok
  refine Nat.le_trans (branch d.elems g p _ _ _ h) ?_
  rw [Nat.add_mul,Nat.pow_succ]
  apply Nat.add_le_add
  · change q d * (n * q d ^ n) ≤ _
    rw [Nat.mul_comm (q d),Nat.mul_assoc]
    exact Nat.le_refl _
  · exact Nat.mul_le_mul_right _ few

#print axioms roots
#print axioms incoming
#print axioms initial
end GateRows
