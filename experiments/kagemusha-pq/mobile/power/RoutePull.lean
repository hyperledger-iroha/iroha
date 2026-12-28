import RouteIndex
import PageRank
import ProbePull

/-!
Transport a read of one permutation's output to its last twelve z words.
The two incoming bases are combined after this transport. All local and
downstream coefficients for one exceptional slot can therefore share a
single one of the ten physical selectors.
-/
namespace RoutePull
open Lean.Grind AffinePull
variable {K : Type} [Field K]

def inner (a x : Nat → K) := sum (fun i => a i * x i) (List.range 12)

def through (m : Nat → Nat → K) (a : Nat → K) (j : Nat) :=
  sum (fun i => a i * m i j) (List.range 12)

def output (m : Nat → Nat → K) (z : Nat → K) (i : Nat) := inner (m i) z

private theorem exchange (f : Nat → Nat → K) (s t : List Nat) :
    sum (fun i => sum (f i) t) s = sum (fun j => sum (fun i => f i j) s) t := by
  induction s with
  | nil => simp only [sum,sum_zero]
  | cons i is ih =>
    simp only [sum,sum_plus,ih]

private theorem right (a : Nat → K) (k : K) (s : List Nat) :
    sum a s * k = sum (fun i => a i * k) s := by
  induction s with
  | nil => simp only [sum,Semiring.zero_mul]
  | cons i is ih => simp only [sum,Semiring.right_distrib,ih]

theorem transport (m : Nat → Nat → K) (a z : Nat → K) :
    inner (through m a) z = inner a (output m z) := by
  unfold inner through output inner
  simp only [right,← sum_times,← Semiring.mul_assoc]
  exact exchange (fun j i => a i * m i j * z j) _ _

def blend (r e : K) (a b : Nat → K) := fun j => r*e*a j + r*b j

theorem distribute (m : Nat → Nat → K) (r e : K) (a b : Nat → K) :
    through m (blend r e a b) = blend r e (through m a) (through m b) := by
  funext j
  simp only [through,blend,Semiring.right_distrib,Semiring.mul_assoc,sum_plus,sum_times]

def carry (n : Nat) (a : Nat → K) := fun j => if n ≤ j then a j else 0
def child (side : Nat) (a : Nat → K) := fun j => if j < 4 then a (4*side+j) else 0

/-- The preceding page has no coefficient in a newly overwritten lane. -/
theorem overwrite (m : Nat → Nat → K) (a z words : Nat → K) (n : Nat) :
    inner a (fun j => if j<n then words j else output m z j) =
      inner (fun j => if j<n then a j else 0) words + inner (through m (carry n a)) z := by
  rw [transport]
  unfold inner carry
  rw [← sum_plus]
  congr 1
  funext j
  dsimp only
  by_cases h : j < n
  · rw [if_pos h,if_pos h,if_neg (by omega),Semiring.zero_mul,Semiring.add_zero]
  · rw [if_neg h,if_neg h,if_pos (by omega),Semiring.zero_mul]
    grind

/-- Ordered child digests occupy slots 0-3 and 4-7. The rest are zero. -/
theorem join (m : Nat → Nat → K) (a x y : Nat → K) :
    inner a (fun j => if j < 4 then output m x j else
      if j < 8 then output m y (j-4) else 0) =
    inner (through m (child 0 a)) x + inner (through m (child 1 a)) y := by
  rw [transport,transport]
  have r : List.range 12 = [0,1,2,3,4,5,6,7,8,9,10,11] := by decide
  simp [inner,child,r,sum,Semiring.mul_zero,Semiring.zero_mul,Semiring.add_zero]
  grind

theorem carryBlend (r e : K) (a b : Nat → K) (n : Nat) :
    carry n (blend r e a b) = blend r e (carry n a) (carry n b) := by
  funext i
  simp only [carry,blend]
  split <;> grind

theorem childBlend (r e : K) (a b : Nat → K) (n : Nat) :
    child n (blend r e a b) = blend r e (child n a) (child n b) := by
  funext i
  simp only [child,blend]
  split <;> grind

/-- Each row contains six terminal z words followed by four raw positions.
The leaf kernel and the fourth-lane correction are combined in rawLeaf.
For an internal node rawInput, rawLeaf and the corresponding words are zero. -/
def selectors (h : Nat) (lastZ edge rawInput rawLeaf : Nat → K) (j : Nat) :=
  if j<6 then lastZ (6*h+j) + edge (6*h+j)
  else rawInput (4*h+(j-6)) + rawLeaf (4*h+(j-6))

theorem zSlot (c : PageRank.Core K) (h k : Nat) (hk : k < 6) (e r : K)
    (lastZ edge rawInput rawLeaf : Nat → K) :
    let s : PageRank.Row K := ⟨h,e,r,selectors h lastZ edge rawInput rawLeaf⟩
    PageRank.pairing (PageRank.row s) (PageRank.column c (230+k)) =
      lastZ (6*h+k) + edge (6*h+k) := by
  dsimp only
  rw [PageRank.exception _ _ _ (by omega)]
  simp only [selectors,if_pos hk]

theorem rawSlot (c : PageRank.Core K) (h k : Nat) (hk : k < 4) (e r : K)
    (lastZ edge rawInput rawLeaf : Nat → K) :
    let s : PageRank.Row K := ⟨h,e,r,selectors h lastZ edge rawInput rawLeaf⟩
    PageRank.pairing (PageRank.row s) (PageRank.column c (236+k)) =
      rawInput (4*h+k) + rawLeaf (4*h+k) := by
  dsimp only
  rw [show 236+k = 230+(6+k) by omega,PageRank.exception _ _ _ (by omega)]
  simp only [selectors,if_neg (show ¬6+k < 6 by omega),show 6+k-6=k by omega]

#print axioms transport
#print axioms distribute
#print axioms overwrite
#print axioms join
#print axioms carryBlend
#print axioms childBlend
#print axioms zSlot
#print axioms rawSlot
end RoutePull
