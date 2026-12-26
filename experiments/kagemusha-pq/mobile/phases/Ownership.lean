import Pivot

/-!
The indices are payload addresses before four-lane interleaving.
Lane-zero blinds and two extra random groups are separate from the
coefficient cube. All computations below use kernel reduction.
-/
namespace RankTwo.Phases
open Setup

def width : Phase → Nat
  | .wires => 106
  | .products => 20
  | .quotient => 81

/-- Ascending addresses within each commitment deadline. -/
def address (p : Phase) (i : Nat) : Nat :=
  if p = .quotient ∧ 32 ≤ i then
    if i < 79 then 128 + i - 32 else 254 + i - 79
  else
    let n := if p = .wires then 53 else if p = .products then 10 else 16
    let off := if p = .wires then 47 else if p = .products then 100 else 110
    off + i % n + 128 * (i / n)

def physical (p : Phase) := (List.range (width p)).map (address p)

def inPlace (p : Phase) : Bool :=
  (physical p).all fun j =>
    decide (j < 256 ∧ (47 ≤ j ∧ j < 126 ∨ 128 ≤ j) ∧
      number 7 (digits 7 (j%128)) = j%128 ∧ owner (digits 7 (j%128)) = p)

def expected (p : Phase) : List Nat :=
  let both := fun start n =>
    (List.range n).map (start + ·) ++ (List.range n).map ((start+128) + ·)
  match p with
  | .wires => both 47 53
  | .products => both 100 10
  | .quotient => both 110 16 ++ (List.range 47).map (128 + ·) ++ [254,255]

set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

theorem ownership (p : Phase) : inPlace p = true ∧ physical p = expected p := by
  cases p <;> decide +kernel

theorem indices :
    number 6 (pivot .wires) = 24 ∧
    number 6 (pivot .products) = 50 ∧
    number 6 (pivot .quotient) = 55 := by decide +kernel

theorem mask_pairs (p : Phase) (d : Bool) :
    128 + number 7 (d,pivot p) ∈ physical p := by
  cases p <;> cases d <;> decide +kernel

#print axioms ownership
#print axioms indices
#print axioms mask_pairs
end RankTwo.Phases
