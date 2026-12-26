import PowerLine
import RowProjection

/-!
Given nonzero normalizing factors, the public challenge on the power line
defines one ordinary MLE of the original data and mask coefficients.
The sumcheck proof and the commitment argument are separate obligations.
-/
namespace RankTwo.Rows
open Setup Lean.Grind
variable {K : Type u} [Field K]

def normal : Nat → K → K → K → K
  | 0, _, _, _ => 1
  | n+1, z, b, t => (1+(z+t*(b-z))) * normal n (z*z) (b*b) t

def coords : (n : Nat) → K → K → K → Vec K n
  | 0, _, _, _ => PUnit.unit
  | n+1, z, b, t =>
    let a := z+t*(b-z)
    (a/(1+a), coords n (z*z) (b*b) t)

theorem bit_weight (a : K) (d : Bool) (nz : 1+a ≠ 0) :
    (if d then a else 1) = (1+a) * (if d then a/(1+a) else 1-a/(1+a)) := by
  have inv : (1+a)*(1+a)⁻¹ = 1 := by grind
  cases d <;> simp only [Bool.false_eq_true,if_false,if_true] <;> grind

theorem normalize (n : Nat) (z b t : K) (nz : normal n z b t ≠ 0) :
    sectionWeight n z b t = fun x => normal n z b t * chi n (coords n z b t) x := by
  induction n generalizing z b with
  | zero =>
    funext x
    change (1:K)=1*1
    grind
  | succ n ih =>
    rw [normal] at nz
    have a : 1+(z+t*(b-z)) ≠ 0 := by intro e; rw [e] at nz; grind
    have c : normal n (z*z) (b*b) t ≠ 0 := by intro e; rw [e] at nz; grind
    funext ⟨d,x⟩
    rw [sectionWeight,bit_weight _ d a,ih _ _ c,normal,coords]
    simp only [chi]
    grind

theorem normalized_eval (n : Nat) (a : Table K n) (z b t : K)
    (nz : normal n z b t ≠ 0) :
    horner t (lineCoeffs n a z b) =
      normal n z b t * mle n a (coords n z b t) := by
  rw [line_eval,normalize _ _ _ _ nz,dot_scale]
  rfl

/-- Honest line verification for any cube sizes. The primary claim, mask
    value and seven rounds enter through carry. Only the n high coefficients
    survive in the line message. -/
theorem coupled (m n : Nat) (A M : Source K m n) (W V : Table K m)
    (r : Vec K m) (z b τ s d : K)
    (data : s = joint m W V (cols m n A z) (cols m n A b))
    (mask : d = joint m W V (cols m n M z) (cols m n M b))
    (nz : mle m W r + mle m V r ≠ 0) :
    let y := carry m n A M W V r z b τ s d
    let h := (lineCoeffs n (project m n A M r τ) z b).tail
    let c := restore (mle m W r) (mle m V r) y h
    h.length = n ∧
      ∀ t, normal n z b t ≠ 0 →
        horner t (c::h) / normal n z b t =
        mle (1+m+n) (allCoeffs m n A M) (query m n r (coords n z b t) τ) := by
  have eq := pair_rows m n A M W V r z b τ s d data mask
  obtain ⟨hl, he, _⟩ := line_open n (project m n A M r τ) z b
    (mle m W r) (mle m V r) _ eq nz
  refine ⟨hl, ?_⟩
  intro t nonzero
  rw [he,normalized_eval _ _ _ _ _ nonzero,project_mle]
  have inv : normal n z b t * (normal n z b t)⁻¹ = 1 := by grind
  grind

/-- The study uses exactly seven column axes and fifteen row axes. -/
theorem wallet (A M : Source K 7 15) (W V : Table K 7)
    (r : Vec K 7) (z b τ s d : K)
    (data : s = joint 7 W V (cols 7 15 A z) (cols 7 15 A b))
    (mask : d = joint 7 W V (cols 7 15 M z) (cols 7 15 M b))
    (nz : mle 7 W r + mle 7 V r ≠ 0) :
    let y := carry 7 15 A M W V r z b τ s d
    let h := (lineCoeffs 15 (project 7 15 A M r τ) z b).tail
    let c := restore (mle 7 W r) (mle 7 V r) y h
    h.length = 15 ∧
      ∀ t, normal 15 z b t ≠ 0 →
        horner t (c::h) / normal 15 z b t =
        mle 23 (allCoeffs 7 15 A M) (query 7 15 r (coords 15 z b t) τ) :=
  coupled 7 15 A M W V r z b τ s d data mask nz

#print axioms bit_weight
#print axioms normalize
#print axioms normalized_eval
#print axioms coupled
#print axioms wallet
end RankTwo.Rows
