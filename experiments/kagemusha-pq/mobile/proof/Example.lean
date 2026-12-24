import Paths

/-!
Two-answer example. The second public linear row is chosen from the first
answer. Both queries read the first component of the same original mask.
-/

namespace UniformMask.Adaptive.Example
open Lean.Grind

variable {F : Type u} [Field F] {I : Type v}

def first (a : I → F) : Query (Coords 2 F) I F where
  linear m := m.atIndex 0
  additive _ _ := rfl
  offset := a

def second (k : F) (b : I → F) : Query (Coords 2 F) I F where
  linear m := m.atIndex 1 + k * m.atIndex 0
  additive m n := by
    change (m.atIndex 1 + n.atIndex 1) + k * (m.atIndex 0 + n.atIndex 0) = _
    grind
  offset := b

/-- Private offsets and a public slope chosen by the first reply. -/
def demo (a : I → F) (k : F → F) (b : F → I → F) : Strategy (Coords 2 F) I F :=
  .ask (first a) (fun y => .ask (second (k y) (b y)) (fun _ => .stop))

theorem onto (a : I → F) (k : F → F) (b : F → I → F)
    (t : List F) (rs : List (Row (Coords 2 F) I F)) (h : (demo a k b).rows t = some rs) :
    Function.Surjective (linear rs) := by
  match t with
  | [] => simp [demo, Strategy.rows] at h
  | [_] => simp [demo, Strategy.rows] at h
  | _ :: _ :: _ :: _ => simp [demo, Strategy.rows] at h
  | [y,z] =>
    simp [demo, Strategy.rows] at h
    subst rs
    intro target
    let u := target.atIndex 0
    let v := target.atIndex 1
    let mask : Coords 2 F := ⟨fun i => if i = 0 then u else v - k y * u⟩
    refine ⟨mask, Coords.ext ?_⟩
    intro i
    change Fin 2 at i
    have cases : i = 0 ∨ i = 1 := by omega
    rcases cases with rfl | rfl
    · rfl
    · change v - k y * u + k y * u = v
      exact AddCommGroup.sub_add_cancel

theorem demo_law (a : I → F) (k : F → F) (b : F → I → F)
    (s : Enumeration (Coords 2 F)) (i j : I) :
    (s.values.map ((demo a k b).run i)).Perm (s.values.map ((demo a k b).run j)) :=
  (demo a k b).complete (onto a k b) s i j

end UniformMask.Adaptive.Example
