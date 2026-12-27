import Std

/-!
Assume one independent product slot per Poseidon2 substitution, a
two-word quadratic message in each round and one terminal first factor
per lane. The profile includes one 48-byte SHA-384 digest.
This counts the subtotal before opening or framing, not all protocols.
-/
namespace PowerCost

def leaves : Nat := 2^23
def permutations : Nat := (5 + 2 + 5) * leaves + 3 * (leaves-1)
def boxes : Nat := (8 * 12 + 22) * permutations
def width (d lanes : Nat) := 48 + 16 * (2*d+lanes)
def laneMin (d : Nat) := (boxes + 2^d - 1) / 2^d

theorem profile :
    permutations = 125829117 ∧ boxes = 14847835806 ∧
    boxes ≤ 2 * 2^33 ∧ width 33 2 = 1136 ∧ 1816 - width 33 2 = 680 ∧
    (4*boxes + 84*leaves)*8 = 480767890368 ∧
    (4*boxes + 84*leaves + 4*33 + 4)*8 + 32 = 480767891488 ∧
    (16*leaves)*512*8 = 549755813888 := by decide

theorem scan : ∀ d : Fin 35, width d.val (laneMin d.val) ≥ 1136 ∧
    (width d.val (laneMin d.val) = 1136 →
      (d.val = 32 ∧ laneMin d.val = 4) ∨ (d.val = 33 ∧ laneMin d.val = 2)) := by
  decide

theorem minimum (d lanes : Nat) (fit : boxes ≤ lanes * 2^d) :
    1136 ≤ width d lanes ∧
    (width d lanes = 1136 → (d=32 ∧ lanes=4) ∨ (d=33 ∧ lanes=2)) := by
  by_cases h : d < 35
  · have small : laneMin d ≤ lanes := by
      unfold laneMin
      apply Nat.le_of_lt_succ
      apply (Nat.div_lt_iff_lt_mul (Nat.pow_pos (by decide : 0 < 2))).mpr
      rw [Nat.succ_mul]
      have pos : 0 < 2^d := Nat.pow_pos (by decide)
      omega
    have test : width d (laneMin d) ≥ 1136 ∧
        (width d (laneMin d) = 1136 →
          (d=32 ∧ laneMin d=4) ∨ (d=33 ∧ laneMin d=2)) := scan ⟨d,h⟩
    unfold width at *
    omega
  · unfold width
    omega

#print axioms profile
#print axioms scan
#print axioms minimum
end PowerCost
