import Fastpq.Security.InteractiveFri

/-! Numerical instantiation of weighted correlated agreement, Appendix C.2.
The coding theorem itself is an explicit premise. All six reduced rates,
the ceiling, the squared exception threshold and conversion to the integer
exception count are checked here, without floating-point arithmetic. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:

namespace Fastpq.Security.Agreement
open Lean.Grind
noncomputable section
open scoped Classical

/-- Write n for domain length and k for the inclusive degree cap, so ρ=k/n.
For τ=1/6 and 36k<n, √ρ/(τ−√ρ) ≤ j iff 36(j+1)²k ≤ j²n.
Both sides of 6(j+1)√ρ ≤ j are nonnegative, so squaring is exact. -/
def ceilingTest (n k j : Nat) := 36 * (j+1)^2 * k ≤ j^2 * n

/-- The least integer at least three satisfying the ceiling test. -/
def Parameter (n k m : Nat) : Prop :=
  3 ≤ m ∧ ceilingTest n k m ∧ ∀ j, 3 ≤ j → j < m → ¬ ceilingTest n k j

/-- The paper's B, squared after bringing the terms over the common
denominator 3ρ^(3/2). The resulting expression is exactly rational. -/
def paperSquare (n k m : Nat) : Rat :=
  let rho := (k : Rat)/(n : Rat)
  let u := (m : Rat)+1/2
  let gamma : Rat := 5/6
  ((n : Rat)*(2*u^5 + 3*u*gamma*rho) + 3*u*rho)^2 / (9*rho^3)

/-- Clear denominators with s=2u. The ratio top/bottom is B². -/
def top (n k m : Nat) :=
  let s := 2*m+1
  n * ((s^5*n + 20*s*k)*n + 24*s*k)^2

def bottom (k : Nat) := 48^2*k^3

def Profile (n b : Nat) : Prop :=
  (n,b) ∈ [(8388608,131072),(524288,8192),(32768,512),(4096,64),(512,8),(128,2)]

/-- The integer inequalities bound ρ between 1/128 and 1/64, put γ
strictly inside the Johnson radius, and give B < 2^20 n ≤ 2^43. -/
def Bounds (n k : Nat) : Prop :=
  0 < k ∧ k < n ∧ n ≤ 128*k ∧ 64*k < n ∧ 36*k < n ∧
    0 < bottom k ∧
    paperSquare n k 3 = (top n k 3 : Rat) / (bottom k : Rat) ∧
    top n k 3 < (2^20*n)^2 * bottom k ∧ 2^20*n ≤ 2^43 ∧
    top n k 3 < (2^43)^2 * bottom k

instance (n k : Nat) : Decidable (Bounds n k) := by unfold Bounds; infer_instance

set_option maxRecDepth 4096 in
set_option maxHeartbeats 1200000 in
theorem profile_bounds {n b : Nat} (profile : Profile n b) :
    Bounds n (b-1) ∧ Parameter n (b-1) 3 := by
  have checked : Bounds n (b-1) := by
    simp only [Profile,List.mem_cons,List.not_mem_nil,or_false,Prod.mk.injEq] at profile
    rcases profile with ⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩|⟨rfl,rfl⟩ <;>
      decide +kernel
  refine ⟨checked,Nat.le_refl _,?_,fun j hj lt => by omega⟩
  have h := checked.2.2.2.1
  unfold ceilingTest
  omega

/-- Comparison with the exact positive threshold mB by clearing
denominators and squaring. The factor for a power batch is its largest
exponent, not the number of terms. -/
def Above (n k parameter exponent hits : Nat) : Prop :=
  exponent^2 * top n k parameter < hits^2 * bottom k

theorem above_of_count {n b exponent hits : Nat} (profile : Profile n b)
    (large : exponent * 2^43 < hits) : Above n (b-1) 3 exponent hits := by
  obtain ⟨⟨_,_,_,_,_,pos,_,_,_,small⟩,_⟩ := profile_bounds profile
  have weak := Nat.mul_le_mul_left (exponent^2) (Nat.le_of_lt small)
  rw [← Nat.mul_assoc, ← Nat.mul_pow] at weak
  have sq : (exponent*2^43)^2 < hits^2 := by
    rw [Nat.pow_two, Nat.pow_two]
    exact Nat.mul_self_lt_mul_self large
  exact Nat.lt_of_le_of_lt weak (Nat.mul_lt_mul_of_pos_right sq pos)

/-- Exceeding the uniform count bound implies the published trigger
with the exact rational square of B for this domain. -/
theorem paper_trigger {n b exponent hits : Nat} (profile : Profile n b)
    (large : exponent * 2^43 < hits) :
    ((exponent^2 : Nat) : Rat) * paperSquare n (b-1) 3 < ((hits^2 : Nat) : Rat) := by
  obtain ⟨⟨_,_,_,_,_,pos,formula,_⟩,_⟩ := profile_bounds profile
  have integer := above_of_count profile large
  unfold Above at integer
  have rat := Rat.natCast_lt_natCast.mpr integer
  rw [Rat.natCast_mul,Rat.natCast_mul] at rat
  have positive := Rat.natCast_pos.mpr pos
  rw [formula]
  apply Rat.lt_of_mul_lt_mul_right _ (Rat.le_of_lt positive)
  rw [Rat.mul_assoc, Rat.div_mul_cancel (Rat.ne_of_gt positive)]
  exact rat

variable {K : Type u} [Field K]

omit [Field K] in
/-- Reindex a path statistic by the distinct domain points. This counts
merged paths with their actual multiplicities, including zero for points
with no surviving starts. -/
theorem reindex {D paths : List K} (nd : D.Nodup) (support : paths ⊆ D)
    (g : K → Nat) :
    tally D (fun y => g y * occurrences paths y) = tally paths g := by
  have one (x : K) (hx : x ∈ D) :
      tally D (fun y => g y * flag (x = y)) = g x := by
    have eq : agreeing D (fun y => x = y) = [x] := by
      have aux (xs : List K) (absent : x ∉ xs) : agreeing xs (fun y => x = y) = [] := by
        apply List.eq_nil_iff_forall_not_mem.mpr
        intro y hy
        obtain ⟨h,rfl⟩ := on_agreeing.mp hy
        exact absent h
      clear support
      induction D with
      | nil => contradiction
      | cons a D ih =>
        obtain ⟨fresh,uniq⟩ := List.nodup_cons.mp nd
        rcases List.mem_cons.mp hx with rfl|mem
        · have tail := aux D fresh
          unfold agreeing at *
          simp [tail]
        · have ne : x ≠ a := fun h => fresh (h ▸ mem)
          have tail := ih uniq mem
          unfold agreeing at *
          simp [ne,tail]
    simp only [Nat.mul_comm (g _),← tally_agreeing,eq,tally_cons,tally_nil,Nat.add_zero]
  simp only [occurrences,← tally_scale]
  rw [tally_swap]
  exact tally_congr (fun x h => one x (support h))

/-- Agreement on a measured subset of the domain. One unit of weight
is 1/8388608 of the initial mass. The cap on each atom is 1/|D|. -/
def close (D : List K) (w : K → Nat) (b : Nat) (f : K → K) : Prop :=
  ∃ g : K → K, GraphDegree.Represented b g ∧
    8388608 ≤ 6 * tally D (fun x => flag (f x = g x) * w x)

theorem close_iff {D paths : List K} (nd : D.Nodup) (w : Weights D paths)
    (b : Nat) (f : K → K) :
    close D (occurrences paths) b f ↔ ¬ Far paths b f := by
  constructor
  · rintro ⟨g,rep,enough⟩ far
    rw [reindex nd w.support] at enough
    exact Nat.not_lt_of_ge enough (far g rep)
  · intro near
    apply Classical.byContradiction
    intro no
    apply near
    intro g rep
    apply Nat.lt_of_not_ge
    intro enough
    exact no ⟨g,rep,by rw [reindex nd w.support]; exact enough⟩

/-- External coding theorem, Ben-Sasson et al., Theorem 4.2 and Corollary
4.4 at γ=5/6. The hypothesis is about agreement sets on distinct domain
points with nonnegative bounded weights. It mentions neither a fold nor
a path. The exact threshold is squared on both sides. -/
def Correlated (coins : List K) : Prop :=
  ∀ (D : List K) (w : K → Nat) (b m : Nat) (words : List (K → K)),
    coins.Nodup → D.Nodup → (∀ x ∈ D, D.length * w x ≤ 8388608) →
    0 < b-1 → b-1 < D.length → 36*(b-1) < D.length →
    Parameter D.length (b-1) m →
    (((words.length-1)^2 : Nat) : Rat) * paperSquare D.length (b-1) m <
      ((tally coins (fun t => flag (close D w b (batch words t))) ^ 2 : Nat) : Rat) →
    ∃ ps : List (K → K), ps.length = words.length ∧
      (∀ p ∈ ps, GraphDegree.Represented b p) ∧
      8388608 ≤ 6 * tally D (fun x => flag (values words x = values ps x) * w x)

/-- Instantiate the weight of a point by counting every surviving start
that reaches it, and convert the common agreement set back to path mass. -/
theorem weighted {coins : List K} (distinct : coins.Nodup) (external : Correlated coins) :
    WeightedAgreement coins := by
  intro D paths b words profile nd w large
  obtain ⟨⟨pos,proper,_,_,radius,_⟩,param⟩ := profile_bounds (n := D.length) (b := b) profile
  have exactRate := paper_trigger (n := D.length) (b := b) (exponent := words.length-1) profile large
  have trigger := external D (occurrences paths) b 3 words distinct nd w.atom pos proper radius param
  simp only [close_iff nd w] at trigger
  obtain ⟨ps,len,deg,good⟩ := trigger exactRate
  rw [reindex nd w.support] at good
  exact ⟨ps,len,deg,good⟩

end
end Fastpq.Security.Agreement
