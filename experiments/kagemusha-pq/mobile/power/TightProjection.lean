import Std

/-! Direct interpolation of the 72 projection groups. The field elements
for a padding or mask lane are zero. The final equality holds per group,
including the last two groups where all three lane terms vanish. -/
namespace TightProjection
open Lean.Grind
variable {K : Type} [Field K]

/-- The high entry of an equality table is x·w, the low entry w − x·w. -/
def branch (w : K) (e : Bool × K) : K :=
  if e.1 then e.2*w else w - e.2*w

def weight (w : K) (bits : List (Bool × K)) := bits.foldl branch w

theorem start (c : K) (bits : List (Bool × K)) :
    weight c bits = c * weight 1 bits := by
  have scale (x : K) (b : List (Bool × K)) :
      weight (c*x) b = c * weight x b := by
    induction b generalizing x with
    | nil => rfl
    | cons e es ih =>
      have step : branch (c*x) e = c * branch x e := by
        unfold branch
        split <;> grind
      change weight (branch (c*x) e) es = c * weight (branch x e) es
      rw [step, ih]
  have h := scale 1 bits
  simpa only [Semiring.mul_one] using h

/-- Equality weights may be factored at any bit boundary. -/
theorem splitAt (c : K) (lo hi : List (Bool × K)) :
    weight c (lo ++ hi) = c * weight 1 lo * weight 1 hi := by
  unfold weight
  rw [List.foldl_append]
  change weight (weight c lo) hi = _
  rw [start (weight c lo), start c]
  rfl

def blend (x y r : K) : K := r * (y - x) + x

def direct (x y z c u v : K) (lo hi : List (Bool × K)) : K :=
  let a := 1 - u
  let b := a - v*a
  let d := u - v*u
  let h := v*a
  let guard := weight 1 lo * weight (c*(v*u)) hi
  h*z + (d*y + (b*x + guard))

/-- Specialize lo to the three low address bits and hi to four high
bits. No nonzero assumptions or challenge distribution enter here. -/
theorem projection (x y z c u v : K) (lo hi : List (Bool × K)) :
    blend (blend x y u) (blend z (weight c (lo ++ hi)) u) v =
      direct x y z c u v lo hi := by
  unfold blend direct
  rw [splitAt, start (c*(v*u))]
  grind

#print axioms projection
end TightProjection
