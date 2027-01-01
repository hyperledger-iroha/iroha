import MaskedView
import JointSeals

/-!
Two successive masked packets with fresh source and seed draws. The
second tag function and offset rule may be selected after the first
tag, seed and masked pair of cubics are known. This is a local
statistical result before conditioning on joint acceptance.
-/
namespace Hider.MaskedView
open Lean.Grind

abbrev View (F Y : Type) := Y × Draw F × Free F
variable {F Y : Type} [Field F] [DecidableEq Y] [DecidableEq (Free F)]
variable (rs : List (Coins F)) (ss : List (Draw F)) (ys : List Y) (zs : List (Free F))
variable (tag : Coins F → Y) (h : Y → Draw F → Free F)

def actual (w : View F Y) := size zs * joint rs tag (translate tag h) w

def reference (w : View F Y) := tagCount rs tag w.1

def mass := size rs * size ss * size zs

omit [Field F] [DecidableEq (Free F)] in
private theorem tag_mass (hy : full ys) :
    total ys (tagCount rs tag) = size rs := by
  unfold tagCount
  rw [swap]
  simp only [show ∀ r, total ys (hit (tag r)) = 1 from fun r => hy (tag r), const, Int.mul_one]

omit [Field F] [DecidableEq (Free F)] in
private theorem positive_ref (w : View F Y) : 0 ≤ reference rs tag w := by
  apply nn
  intro i
  unfold hit
  split <;> decide

private theorem positive_actual (w : View F Y) : 0 ≤ actual rs zs tag h w := by
  apply Int.mul_nonneg (sz zs)
  apply nn
  intro i
  unfold hit
  split <;> split <;> decide

omit [Field F] [DecidableEq (Free F)] in
private theorem total_ref (hy : full ys) :
    total (space ss ys zs) (reference rs tag) = mass rs ss zs := by
  simp only [space,grid_sum,grid_size,reference,const,scale,tag_mass rs ys tag hy,mass]
  grind

private theorem total_actual (hy : full ys) (hz : full zs) :
    total (space ss ys zs) (actual rs zs tag h) = mass rs ss zs := by
  have row (y : Y) (s : Draw F) :
      total zs (fun z => joint rs tag (translate tag h) (y,s,z)) = tagCount rs tag y := by
    unfold joint tagCount
    rw [swap]
    apply sum_eq
    intro r
    dsimp only
    rw [scale,hz,Int.mul_one]
  unfold actual
  rw [scale]
  simp only [space,grid_sum,row,const,scale,tag_mass rs ys tag hy,mass]
  grind

variable [DecidableEq (Words F 12)] [DecidableEq (Draw F)] [DecidableEq (Coins F)]
variable (cs : List (Words F 12))
variable (tag₂ : View F Y → Coins F → Y) (h₂ : View F Y → Y → Draw F → Free F)

/-- The bound is against a joint reference with the correct conditional
tags and fresh independent uniform free cubics at each step. -/
theorem parents (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^29) (ns : size ss = prime^28) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^16) :
    let l := space ss ys zs
    let n := mass rs ss zs
    let f := sequential (actual rs zs tag h) (fun w => actual rs zs (tag₂ w) (h₂ w))
    let g := sequential (reference rs tag) (fun w => reference rs (tag₂ w))
    2^223 * deltaSum (grid l l) f g < 2*n*n := by
  have one (t : Coins F → Y) (u : Y → Draw F → Free F) :
      2^224 * deltaSum (space ss ys zs) (actual rs zs t u) (reference rs t) <
        2 * mass rs ss zs := by
    have d := distance16 rs ss ys zs t u cs hr hs hc hy hz nr ns nc ny nz
    rw [show 2 * mass rs ss zs = denom rs ss zs by simp [mass,denom,Int.mul_assoc]]
    exact d.2.2.2
  apply two_draws
  · unfold mass; rw [nr,ns,nz]; decide +kernel
  · exact positive_ref rs tag
  · exact fun w => positive_actual rs zs (tag₂ w) (h₂ w)
  · exact total_ref rs ss ys zs tag hy
  · exact fun w => total_actual rs ss ys zs (tag₂ w) (h₂ w) hy hz
  · exact one tag h
  · exact fun w => one (tag₂ w) (h₂ w)

end Hider.MaskedView
#print axioms Hider.MaskedView.parents
