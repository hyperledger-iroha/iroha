import Fastpq.Security.Curve
import Sumeragi.AvailabilityInterpolation
import ArkLib.Data.CodingTheory.ReedSolomon.MutualCorrelatedAgreement.Johnson.Curves
import Mathlib.Algebra.Field.MinimalAxioms
import Mathlib.Data.List.OfFn

/-! Prove the exact interface used by Fastpq.Security.MeasuredAgreement.
The source for the interface and for Horner evaluation is shared verbatim
with the dependency-free Iroha project. No statistical assumption occurs
in this file. -/

open Polynomial ReedSolomon ReedSolomon.HiddenDerivative
open Sumeragi.Availability.Interpolation (evaluate)

namespace Fastpq.Security.Curve
noncomputable section

private theorem parameters {n D : ℕ} (_pos : 0 < D) (low : n ≤ 128*D) (high : 64*D < n) :
    johnsonAgreement n D (1/24) * n ≤ ((↑((n + 5) / 6) : ℝ)) ∧
    (8/3:ℝ) * n * johnsonT n D (1/24) ^ 3 / johnsonRhoMinus n D ≤ 16384 * n := by
  have hn : 0 < (n:ℝ) := by exact_mod_cast (show 0 < n by omega)
  have lo : 1/128 ≤ johnsonRhoMinus n D := by
    rw [johnsonRhoMinus, le_div_iff₀ hn]
    linarith [show (n:ℝ) ≤ 128*D by exact_mod_cast low]
  have hi : johnsonRhoMinus n D ≤ (1/8:ℝ)^2 := by
    rw [johnsonRhoMinus, div_le_iff₀ hn]
    linarith [show 64*(D:ℝ) < n by exact_mod_cast high]
  have sq : Real.sqrt (johnsonRhoMinus n D) ≤ 1/8 :=
    (Real.sqrt_le_iff.mpr ⟨by norm_num,hi⟩)
  have m : johnsonM n D (1/24) = 3 := by
    apply max_eq_right
    apply Nat.ceil_le.mpr
    rw [div_le_iff₀ (by norm_num : (0:ℝ) < 2*(1/24))]
    norm_num
    linarith
  constructor
  · have ceil : (n:ℝ) ≤ 6*(↑((n+5)/6) : ℝ) :=
      by exact_mod_cast (show n ≤ 6*((n+5)/6) by omega)
    unfold johnsonAgreement
    linarith [mul_le_mul_of_nonneg_right sq hn.le]
  · rw [johnsonT,m,div_le_iff₀ (by linarith : 0 < johnsonRhoMinus n D)]
    norm_num
    linarith [mul_le_mul_of_nonneg_left lo hn.le]

section
variable {F : Type*} [Field F]

private theorem horner {n : ℕ} (v : Fin n → F) (x : F) :
    evaluate (List.ofFn v) x = ∑ i, x^i.val * v i := by
  induction n with
  | zero => simp [evaluate]
  | succ n ih =>
    rw [List.ofFn_succ, evaluate, ih, Fin.sum_univ_succ, Finset.mul_sum]
    simp only [Fin.val_zero, pow_zero, one_mul, Fin.val_succ, pow_succ']
    simp only [mul_assoc]

open Classical in
private theorem as_poly {n : ℕ} (v : Fin n → F) (x : F) :
    evaluate (List.ofFn v) x = (Polynomial.ofFn n v).eval x := by
  rw [horner, Polynomial.ofFn_eq_sum_monomial, Polynomial.eval_finsetSum]
  simp [mul_comm]

private theorem coefficients {b : ℕ} (pos : 0 < b) {P : F[X]} (deg : P.degree < b) :
    ∃ cs : List F, cs.length ≤ b ∧ ∀ x, evaluate cs x = P.eval x := by
  classical
  have h : P.natDegree < b := by
    by_cases z : P = 0
    · simpa [z] using pos
    exact (natDegree_lt_iff_degree_lt z).mpr deg
  refine ⟨List.ofFn (Polynomial.toFn b P), by simp, fun x => ?_⟩
  rw [as_poly,Polynomial.ofFn_comp_toFn_eq_id_of_natDegree_lt h]

private theorem array {α : Type*} {n : ℕ} {xs : List α} (h : xs.length = n) :
    ∃ a : Fin n → α, xs = List.ofFn a := by
  subst n
  exact ⟨xs.get,(List.ofFn_get xs).symm⟩

/-- The curve theorem supplies one exceptional set before any choice of
matched indices. Pass from indexed polynomials back to coefficient lists,
including the zero polynomial. -/
theorem exactField : Exact (evaluate (F := F)) := by
  classical
  intro D b words M nd len pos lo hi _
  obtain ⟨v,rfl⟩ := array len
  let d : Fin D.length ↪ F := ⟨D.get,nd.injective_get⟩
  let w : Fin (M+1) → Fin D.length → F := fun j i => v j (d i)
  obtain ⟨threshold,budget⟩ := parameters pos lo hi
  obtain ⟨ex,size,good⟩ := exists_johnson_curve_exactPowerAgreement_closed d w
    (D := b-1) pos (by omega) (by norm_num : (0:ℝ) < 1/24) threshold
  refine ⟨ex.toList,?_,?_⟩
  · rw [Finset.length_toList]
    exact_mod_cast size.trans (mul_le_mul_of_nonneg_left budget (Nat.cast_nonneg M))
  intro z hz cs A small unique sub dense hits
  let P := Polynomial.ofFn cs.length cs.get
  have hd : P.degree < (↑(b-1) : WithBot ℕ) + 1 := by
    rw [← Nat.cast_succ, Nat.succ_eq_add_one, Nat.sub_add_cancel (by omega : 1 ≤ b)]
    exact lt_of_lt_of_le (Polynomial.ofFn_degree_lt cs.get) (by exact_mod_cast small)
  let S := polynomialAgreementSet d (powerBatchedWord w z) P
  have matchAt (i : Fin D.length) (h : d i ∈ A) : i ∈ S := by
    apply Finset.mem_filter.mpr
    refine ⟨Finset.mem_univ _,?_⟩
    have h' := hits _ h
    rw [List.map_ofFn,horner] at h'
    change (Polynomial.ofFn _ _).eval _ = _
    rw [← as_poly,List.ofFn_get]
    exact h'.symm
  have indexed (x : F) (hx : x ∈ A) : ∃ i ∈ S, d i = x := by
    obtain ⟨i,hi⟩ := List.mem_iff_get.mp (sub hx)
    exact ⟨i,matchAt i (show D.get i ∈ A from hi.symm ▸ hx),hi⟩
  have many : (D.length+5)/6 ≤ S.card := by
    have subset : A.toFinset ⊆ S.image d := by
      intro x hx
      exact Finset.mem_image.mpr (indexed x (List.mem_toFinset.mp hx))
    have le := (Finset.card_le_card subset).trans Finset.card_image_le
    rw [List.toFinset_card_of_nodup unique] at le
    omega
  obtain ⟨ps,degree,_,joint⟩ := good z (by simpa using hz) P hd many
  refine ⟨List.ofFn (fun j => fun x => (ps j).eval x),by simp,?_,?_⟩
  · intro p hp
    obtain ⟨j,rfl⟩ := List.mem_ofFn.mp hp
    have bound := degree j
    rw [Nat.sub_add_cancel (by omega : 1 ≤ b)] at bound
    exact coefficients (by omega : 0 < b) bound
  · intro x hx
    obtain ⟨i,hi,rfl⟩ := indexed x hx
    have same : i ∈ commonCurveAgreementSet d w ps := by
      rw [← joint]
      exact Finset.mem_filter.mpr ⟨Finset.mem_univ _, (Finset.mem_filter.mp hi).2⟩
    have at_i := (Finset.mem_filter.mp same).2
    rw [List.map_ofFn,List.map_ofFn]
    exact congrArg List.ofFn (funext fun j => (at_i j).symm)
end

/-- Convert the standard-library field to a mathlib field on the same
carrier. Horner uses only zero, addition and multiplication. -/
theorem proved {K : Type*} [k : Lean.Grind.Field K] : Exact (@evaluate K k) := by
  let : Zero K := ⟨(0 : K)⟩
  let : One K := ⟨(1 : K)⟩
  let m : Field K := Field.ofMinimalAxioms K Lean.Grind.AddCommMonoid.add_assoc
    Lean.Grind.AddCommMonoid.zero_add Lean.Grind.AddCommGroup.neg_add_cancel
    Lean.Grind.Semiring.mul_assoc Lean.Grind.CommSemiring.mul_comm
    Lean.Grind.Semiring.one_mul (fun _ h => Lean.Grind.Field.mul_inv_cancel h)
    Lean.Grind.Field.inv_zero Lean.Grind.Semiring.left_distrib
    ⟨0,1,Lean.Grind.Field.zero_ne_one⟩
  have same : @evaluate K k = @evaluate K (Field.toGrindField (K := K)) := by
    funext xs x
    induction xs with
    | nil => rfl
    | cons c cs ih => exact congrArg (fun y : K => c + x * y) ih
  rw [same]
  exact @exactField K m

end
end Fastpq.Security.Curve

#print axioms Fastpq.Security.Curve.proved
