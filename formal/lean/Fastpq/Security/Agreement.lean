import Fastpq.Security.AgreementSets

/-! Numerical instantiation of weighted correlated agreement, Appendix C.2.
Only the four largest widths require a given-set premise. The six rates,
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

/-- The remaining unweighted given-set theorem (Ben-Sasson et al.,
Theorem 4.3 with the curve threshold of Theorem 4.2). There is no premise
for widths 8 or 2. Each good scalar may have its own polynomial and
specified set of matches. The conclusion uses one of these very sets. -/
def Correlated (coins : List K) : Prop :=
  ∀ (D T : List K) (b : Nat) (words : List (K → K)) (A : K → List K),
    (D.length,b) ∈ [(8388608,131072),(524288,8192),(32768,512),(4096,64)] →
    D.Nodup → T.Nodup → T ⊆ coins →
    (∀ t ∈ T, Fits D b words t (A t)) →
    (((words.length-1)^2 : Nat) : Rat) * paperSquare D.length (b-1) 3 <
      ((T.length^2 : Nat) : Rat) →
    ∃ t ∈ T, Common b words (A t)

theorem given_sets {coins D T : List K} {b : Nat} {words : List (K → K)}
    {A : K → List K} (external : Correlated coins) (profile : Profile D.length b)
    (nd : D.Nodup) (nt : T.Nodup) (sub : T ⊆ coins)
    (rows : ∀ t ∈ T, Fits D b words t (A t))
    (many : (words.length-1)*2^43 < T.length) :
    ∃ t ∈ T, Common b words (A t) := by
  have cases' : (D.length,b) ∈ [(8388608,131072),(524288,8192),(32768,512),(4096,64)] ∨
      (0 < D.length ∧ 42*(b-1) ≤ D.length ∧ 7^b * D.length ≤ 2^43) := by
    simp only [Profile,List.mem_cons,List.not_mem_nil,or_false] at profile
    rcases profile with h|h|h|h|h|h
    · exact .inl (by simp [h])
    · exact .inl (by simp [h])
    · exact .inl (by simp [h])
    · exact .inl (by simp [h])
    · obtain ⟨n,e⟩ := Prod.mk.inj h
      right; rw [n,e]; decide
    · obtain ⟨n,e⟩ := Prod.mk.inj h
      right; rw [n,e]; decide
  rcases cases' with big|⟨pos,room,bound⟩
  · exact external D T b words A big nd nt sub rows (paper_trigger profile many)
  · apply small nt pos room rows
    rw [← Nat.mul_assoc,Nat.mul_comm _ (words.length-1)]
    exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_left _ bound) many

omit [Field K] in
private theorem set_density {D : List K} {w : K → Nat} {P : K → Prop}
    (atom : ∀ x ∈ D, D.length * w x ≤ 8388608)
    (mass : 8388608 ≤ 6 * tally D (fun x => flag (P x) * w x)) :
    D.length ≤ 6 * (agreeing D P).length := by
  rw [← tally_agreeing] at mass
  have cap : D.length * tally (agreeing D P) w ≤ (agreeing D P).length * 8388608 := by
    rw [← tally_scale, ← tally_const]
    exact tally_mono fun _ hx => atom _ (on_agreeing.mp hx).1
  have enough := Nat.mul_le_mul_left D.length mass
  rw [Nat.mul_left_comm D.length] at enough
  have h := Nat.le_trans enough (Nat.mul_le_mul_left 6 cap)
  rw [← Nat.mul_assoc] at h
  exact Nat.le_of_mul_le_mul_right h (by decide)

/-- Prove the weighted implication, including the conversion from path
counts to ordinary density and the return to the original path mass. -/
theorem weighted {coins : List K} (distinct : coins.Nodup) (external : Correlated coins) :
    WeightedAgreement coins := by
  intro D paths b words profile nd w large
  let near t := close D (occurrences paths) b (batch words t)
  let T := agreeing coins near
  have many : (words.length-1)*2^43 < T.length := by
    simpa only [T,near,agreeing_count,close_iff nd w] using large
  let p (t : K) := if h : near t then Classical.choose h else (fun _ => 0)
  let matchAt t x := batch words t x = p t x
  let A t := agreeing D (matchAt t)
  have spec (t : K) (ht : t ∈ T) : GraphDegree.Represented b (p t) ∧
      8388608 ≤ 6 * tally D (fun x => flag (matchAt t x) * occurrences paths x) := by
    have h : near t := (on_agreeing.mp ht).2
    simp only [matchAt,p,dif_pos h]
    exact Classical.choose_spec h
  have rows (t : K) (ht : t ∈ T) : Fits D b words t (A t) :=
    ⟨fun _ hx => (on_agreeing.mp hx).1,nd.sublist List.filter_sublist,
      set_density w.atom (spec t ht).2,p t,(spec t ht).1,fun _ hx => (on_agreeing.mp hx).2⟩
  obtain ⟨t,ht,ps,len,deg,common⟩ := given_sets external profile nd
    (distinct.sublist List.filter_sublist) (fun _ h => (on_agreeing.mp h).1) rows many
  refine ⟨ps,len,deg,?_⟩
  rw [← reindex nd w.support]
  apply Nat.le_trans (spec t ht).2
  apply Nat.mul_le_mul_left
  exact tally_mono fun x hx => Nat.mul_le_mul_right _ (flag_mono fun h =>
    common x (on_agreeing.mpr ⟨hx,h⟩))

end
end Fastpq.Security.Agreement
