import FastpqGroupArithmetic
import FastpqGroupInverse

/-! Connect the operand slots of the four encoded routines to the exact
coordinate formulas. Scratch fields and scratch registers are arbitrary.
The three-field double is used in place. -/
namespace Fastpq.Security.GroupCalls
open GroupScan (Field Registers)
open GroupPointBase (Extended Bounded Signed view)
open GroupSchedule (Incoming program execute triple)
open GroupDouble (Relations window signing)
open IteratorMapping (Process)
set_option maxRecDepth 16000
set_option maxHeartbeats 1800000

abbrev Scratch := Nat → Field

def partialStep (s : Incoming) (m : Scratch) (p : Extended) :=
  program (execute s) GroupSites.pdouble true false p p m

def fullStep (s : Incoming) (m : Scratch) (p : Extended) :=
  program (execute s) GroupSites.epdouble true false p p m

def four (s : Incoming) (m : Scratch) (p : Extended) :=
  let twice := partialStep s m
  fullStep s m (twice (twice (twice p)))

theorem four_eq (s : Incoming) (m : Scratch) (p : Extended) : four s m p = window p := by
  have h₃ : partialStep s m = GroupDouble.pdouble := by
    funext a
    exact (GroupSchedule.doubling s a a m true false).2
  have h₄ : fullStep s m = GroupDouble.epdouble := by
    funext a
    exact (GroupSchedule.doubling s a a m true false).1
  rw [four,h₃,h₄]
  rfl

theorem doubles (s : Incoming) (m : Scratch) (p : Extended) (hp : Bounded p)
    (curve : Relations (view p)) :
    Bounded (four s m p) ∧ Relations (view (four s m p)) ∧
    signing (signing (signing (signing (view p)))) =
      GroupDouble.stretch GroupDouble.windowFactor (view (four s m p)) := by
  rw [four_eq]
  exact ⟨(GroupDouble.window_eq p hp).1,GroupDouble.window_projective p hp curve⟩

theorem plus (s : Incoming) (m : Scratch) (l r : Bool) (p q : Extended)
    (hp : Signed p) (hq : Signed q) :
    let z := program (execute s) GroupSites.epadd l r p q m
    Bounded z ∧ view z = SignatureInput.add (view p) (view q) := by
  rw [GroupSchedule.addition]
  exact GroupPoint.correct p q hp hq

theorem mixed (s : Incoming) (m : Scratch) (l r : Bool) (p : Extended)
    (t : Registers) (extra : Field) (x y : Nat) (hp : Signed p) (ht : GroupPoint.Precomputed t x y) :
    let z := program (execute s) GroupSites.pepadd l r p (triple t extra) m
    Bounded z ∧ view z = SignatureInput.add (view p) (SignatureInput.affine x y) := by
  rw [GroupSchedule.mixed]
  exact GroupPoint.mixed p t x y hp ht

structure Checked (image : Process) (slide : Nat) : Prop where
  linked : ∃ ws, ContextLink.words image (slide+GroupText.entry) 5546 = some ws ∧ GroupSites.Image ws
  top : ∀ x, x < 2^64 → GroupOps.setTop x = x ||| 2^63
  linear : GroupLinear.Checked
  inverse : GroupInverse.Checked
  curve : GroupCurve.Checked
  table : GroupBuild.Checked
  selection : GroupVariable.Checked
  extended : ∀ s m l r p q, Signed p → Signed q →
    let z := program (execute s) GroupSites.epadd l r p q m
    Bounded z ∧ view z = SignatureInput.add (view p) (view q)
  fixed : ∀ s m l r p t extra x y, Signed p → GroupPoint.Precomputed t x y →
    let z := program (execute s) GroupSites.pepadd l r p (triple t extra) m
    Bounded z ∧ view z = SignatureInput.add (view p) (SignatureInput.affine x y)
  window : ∀ s m p, Bounded p → Relations (view p) →
    Bounded (four s m p) ∧ Relations (view (four s m p)) ∧
    signing (signing (signing (signing (view p)))) =
      GroupDouble.stretch GroupDouble.windowFactor (view (four s m p))

theorem checked {image : Process} {slide : Nat} (h : GroupLink.Mapped image slide)
    (v : ScalarLink.Valid slide) : Checked image slide :=
  ⟨GroupSites.linked h v,GroupOps.setTop_eq,GroupLinear.checked,GroupInverse.checked,
    GroupCurve.checked,GroupBuild.checked,GroupVariable.checked,plus,mixed,doubles⟩

end Fastpq.Security.GroupCalls
