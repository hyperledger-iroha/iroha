import Std

/-!
A mask names the set of axes factored out of a graph value. Scan the
same finite list in both branches. Common bits cancel using no inverse.
The actual compiler assigns bits to axes and checks all axis inverses.
-/
namespace Gap.Scale
open Lean.Grind
variable {E : Type} [Field E]

def weight (axes : List E) (bits : List Bool) : E :=
  match axes, bits with
  | t :: ts, h :: hs => (if h then t else 1) * weight ts hs
  | _, _ => 1

def ratio (axes : List E) (hi lo : List Bool) : E :=
  match axes, hi, lo with
  | t :: ts, h :: hs, l :: ls =>
    (if h == l then 1 else if h then t else t⁻¹) * ratio ts hs ls
  | _, _, _ => 1

theorem restore (ts : List E) (hi lo : List Bool)
    (hh : hi.length = ts.length) (hl : lo.length = ts.length)
    (nz : ∀ t ∈ ts, t ≠ 0) :
    weight ts lo * ratio ts hi lo = weight ts hi := by
  induction ts generalizing hi lo with
  | nil => simp [weight, ratio] <;> grind
  | cons t ts ih =>
    cases hi with
    | nil => simp at hh
    | cons h hs =>
      cases lo with
      | nil => simp at hl
      | cons l ls =>
        simp only [List.length_cons, Nat.succ.injEq] at hh hl
        have sub := ih hs ls hh hl (fun x hx => nz x (by simp [hx]))
        have inv := Field.mul_inv_cancel (nz t (by simp))
        cases h <;> cases l <;> simp [weight, ratio] <;> grind

/-- The low child's weight is factored out of the combined node.
    The high mask includes the current axis. -/
theorem line (ts : List E) (hi lo : List Bool) (a b : E)
    (hh : hi.length = ts.length) (hl : lo.length = ts.length)
    (nz : ∀ t ∈ ts, t ≠ 0) :
    weight ts lo * (a + ratio ts hi lo * b) =
      weight ts lo * a + weight ts hi * b := by
  have := restore ts hi lo hh hl nz
  grind

/-- A high-only branch adds one factor to the deferred scale. -/
theorem defer (t x : E) (ts : List E) (mask : List Bool) :
    weight (t :: ts) (true :: mask) * x = t * (weight ts mask * x) := by
  simp [weight]
  grind

#print axioms restore
#print axioms line
#print axioms defer
end Gap.Scale
