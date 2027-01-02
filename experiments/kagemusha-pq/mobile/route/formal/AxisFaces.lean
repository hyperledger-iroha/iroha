import Interval

/-!
For the fixed 20-bit layout, every pair of distinct axes except (0,2)
has a two-dimensional face whose two diagonal products of support
indicators differ. This is a finite statement about the mask alone.
-/
namespace Gap.AxisFaces

/-- The seven excluded intervals, together with the low pad endpoint. -/
def mask (k : Nat) : Bool :=
  Interval.exclude 493727 k || decide (k = 1048480)

private def clearBit (k i : Nat) := if k.testBit i then k - 2^i else k

/-- A small certificate for 189 of the 190 unordered pairs. The ordinary interior
    axes use the start of a two-word run. The boundary axes use one of
    three offsets with both varying bits cleared. -/
private def base (i j : Nat) : Nat :=
  if i = 0 then
    if j = 3 ∨ j = 4 then 1048480
    else clearBit 1048476 j
  else if j < 18 then 524288
  else clearBit (clearBit (if 2 ≤ i ∧ i ≤ 4 then 1048477 else 1048476) i) j

set_option maxRecDepth 4096 in
set_option maxHeartbeats 3000000 in
private theorem certificate :
    ∀ j ∈ List.range 20, ∀ i ∈ List.range j, i ≠ 0 ∨ j ≠ 2 →
      let k := base i j
      k.testBit i = false ∧ k.testBit j = false ∧ k+2^i+2^j < 2^20 ∧
      (mask k && mask (k+2^i+2^j)) ≠ (mask (k+2^i) && mask (k+2^j)) := by
  decide +kernel

/-- Exactly one diagonal consists entirely of masked positions. -/
theorem faces (i j : Nat) (hij : i < j) (hj : j < 20) (ok : i ≠ 0 ∨ j ≠ 2) :
    ∃ k : Nat, k.testBit i = false ∧ k.testBit j = false ∧ k+2^i+2^j < 2^20 ∧
      (mask k && mask (k+2^i+2^j)) ≠ (mask (k+2^i) && mask (k+2^j)) :=
  ⟨base i j, certificate j (List.mem_range.mpr hj) i (List.mem_range.mpr hij) ok⟩

end Gap.AxisFaces

#print axioms Gap.AxisFaces.faces
