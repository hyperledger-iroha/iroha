import Counts

/-!
Two independent linear checks of a previously fixed discrepancy vector.
All other challenges may be fixed when counting the two coefficients
on a mismatched row. Neither Fiat–Shamir nor a commitment opening is
part of this lemma.
-/
namespace DirectCounts
open Lean.Grind
open scoped Classical
variable {K : Type} [Field K]

theorem single (xs : List K) (nd : xs.Nodup) (e t : K) (bad : e ≠ 0) :
    S (fun x => eq (e*x+t) 0) xs ≤ 1 := by
  let z := e⁻¹ * (-t)
  have h : (fun x => eq (e*x+t) 0) = eq z := by
    funext x
    have div : e⁻¹ * e = 1 := by grind
    have h1 : e*z+t = 0 := by unfold z; grind
    have u : e*x+t = 0 ↔ z = x := by
      constructor
      · intro p
        have a : e⁻¹ * (e*x+t) = e⁻¹*0 := by rw [p]
        unfold z
        grind
      · intro p; rw [←p]; exact h1
    unfold eq
    simp only [u]
  rw [h]
  have b := test xs nd z (fun _ => 1)
  simp only [Int.one_mul] at b
  rw [b]
  split <;> decide

theorem twice (xs : List K) (nd : xs.Nodup) (e t u : K) (bad : e ≠ 0) :
    S (fun x => S (fun y => eq (e*x+t) 0 * eq (e*y+u) 0) xs) xs ≤ 1 := by
  have m := mono xs (fun x => S (fun y => eq (e*x+t) 0 * eq (e*y+u) 0) xs)
    (fun x => eq (e*x+t) 0) (by
      intro x _
      simp only [scale]
      have p := Int.mul_le_mul_of_nonneg_left (single xs nd e u bad)
        (show 0 ≤ eq (e*x+t) 0 from by unfold eq; split <;> decide)
      rw [Int.mul_one] at p
      exact p)
  exact Int.le_trans m (single xs nd e t bad)
#print axioms single
#print axioms twice
end DirectCounts
