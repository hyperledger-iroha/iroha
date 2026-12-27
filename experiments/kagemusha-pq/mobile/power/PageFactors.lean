import ProjectionAddress
import ProbePull

/-!
The two address factors used by the matrix pass. The page index splits
into 12 low and 15 high bits. The class occupies the highest 4 bits.
Address equality includes lane parity. Terminal equality omits it.
-/
namespace PageFactors
open Setup Lean.Grind RankTwo.Transpose RankTwo.Transpose.FullDomain ProjectionAddress
variable {K : Type} [Field K]

theorem bounded (n : Nat) (x : Bits n) : number n x < 2^n := by
  induction n with
  | zero => cases x; decide
  | succ n ih =>
    obtain ⟨b,x⟩ := x
    have h := ih x
    cases b <;> rw [number,Nat.pow_succ] <;> simp <;> omega

theorem slices (u : Bits 12) (v : Bits 11) (c : Bits 4) :
    let j := number 23 (plus 11 12 u v)
    let id := number 4 c * 8388608 + j
    id % 4096 = number 12 u ∧
    id / 4096 = number 15 (plus 4 11 v c) ∧
    id < 134217728 := by
  have hu := bounded 12 u
  have hv := bounded 11 v
  have hc := bounded 4 c
  dsimp only
  have hl := index_number 11 12 u v
  have hh := index_number 4 11 v c
  change number 23 (plus 11 12 u v) = number 12 u + 4096*number 11 v at hl
  change number 15 (plus 4 11 v c) = number 11 v + 2048*number 4 c at hh
  rw [hl,hh]
  omega

theorem pair (r₀ : Vec K 6) (e₀ : Vec K 7) (r₁ e₁ : Vec K 12) (r₂ e₂ : Vec K 15)
    (b : Bits 6) (p : Bool) (u : Bits 12) (v : Bits 15) :
    let r := plus 27 6 r₀ (plus 15 12 r₁ r₂)
    let e := plus 27 7 e₀ (plus 15 12 e₁ e₂)
    let i := plus 27 6 b (plus 15 12 u v)
    let j := plus 27 7 (p,b) (plus 15 12 u v)
    let a₀ := chi 6 r₀ b * chi 7 e₀ (p,b)
    let a₁ := chi 12 r₁ u * chi 12 e₁ u
    let a₂ := chi 15 r₂ v * chi 15 e₂ v
    chi 33 r i * chi 34 e j = (a₁*a₂)*a₀ ∧
    chi 33 r i = (chi 12 r₁ u * chi 15 r₂ v)*chi 6 r₀ b := by
  dsimp only
  have h₁ := weight 27 6 r₀ (plus 15 12 r₁ r₂) b (plus 15 12 u v)
  have h₂ := weight 27 7 e₀ (plus 15 12 e₁ e₂) (p,b) (plus 15 12 u v)
  rw [weight 15 12] at h₁ h₂
  rw [h₁,h₂]
  grind

theorem order (b : Bits 6) (p : Bool) (u : Bits 12) (v : Bits 15) :
    let i := plus 27 6 b (plus 15 12 u v)
    let j := plus 27 7 (p,b) (plus 15 12 u v)
    number 34 j = 2*number 33 i + (if p then 1 else 0) := by
  dsimp only
  have h₁ := index_number 27 6 b (plus 15 12 u v)
  have h₂ := index_number 27 7 (p,b) (plus 15 12 u v)
  rw [h₁,h₂]
  rw [show number 7 (p,b) = (if p then 1 else 0) + 2 * number 6 b from rfl]
  omega

#print axioms slices
#print axioms pair
#print axioms order
end PageFactors
