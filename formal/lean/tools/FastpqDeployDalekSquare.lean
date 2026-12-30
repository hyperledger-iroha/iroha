import FastpqDeployDalekSquareField
import FastpqDeployDalekSquareBound

/-! Loop invariants at powLast word 5. Arithmetic holds for any number
of unrolled bodies. A positive W1 count supplies the separate proof
that the linked conditional branch takes exactly that many iterations. -/
namespace Fastpq.Security.DeployDalekSquare
open DeployDalekMachine (State half)
open DeployDalekLoop (Trace Exit)
open DeployDalekCalls (body repeatBody)
open StrictField (Limbs Loose value)
open DeployDalekStep (square)
set_option maxRecDepth 18000
set_option maxHeartbeats 900000

def iterate (x : Limbs) : Nat → Limbs
  | 0 => x
  | n+1 => square (iterate x n)

theorem successor (x : Limbs) (n : Nat) :
    iterate (square x) n = iterate x (n+1) := by
  induction n with
  | zero => rfl
  | succ n ih => exact congrArg square ih

theorem field (x : Limbs) (n : Nat) (h : Loose x) :
    Loose (iterate x n) ∧ value (iterate x n) = SignatureInput.squares (value x) n := by
  induction n with
  | zero =>
    refine ⟨h,?_⟩
    simp only [iterate,value,SignatureInput.squares,Nat.mod_mod]
  | succ n ih =>
    exact ⟨square_loose ih.1,(square_value ih.1).trans (congrArg SignatureInput.square ih.2)⟩

private theorem counter (s : State) :
    (DeployDalekLoop.subs s).g.size = s.g.size ∧ (DeployDalekLoop.subs s).x 9 = s.x 9 := by
  simp only [DeployDalekLoop.subs,State.put,State.base,State.x,State.raw,
    Array.size_setIfInBounds,Nat.reduceEqDiff,↓reduceIte,
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 9),and_self]

theorem invariant (s : State) :
    (body s).g.size = s.g.size ∧ (body s).x 9 = s.x 9 := by
  have k := (DeployDalekLoop.preserved s).1
  have factor : (DeployDalekLoop.prefixState s).x 9 = s.x 9 :=
    k.2.2.2.2 9 (by decide)
  rw [DeployDalekLoop.countdown]
  have h := counter (DeployDalekLoop.prefixState s)
  exact ⟨h.1.trans k.1,h.2.trans factor⟩

private theorem check (s : State) (b : Bool) :
    (s.check b).g.size = s.g.size ∧ (s.check b).x 9 = s.x 9 ∧ limbs (s.check b) = limbs s :=
  ⟨rfl,rfl,rfl⟩

theorem iterated (s : State) (n : Nat) (width : s.g.size = 32) (factor : s.x 9 = 19)
    (bound : Loose (limbs s)) :
    limbs (repeatBody n s) = iterate (limbs s) n := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    let t := body s
    let b := t.z == (n == 0)
    have a := check t b
    have k := invariant s
    have wd := a.1.trans (k.1.trans width)
    have fac := a.2.1.trans (k.2.trans factor)
    have sq : limbs (t.check b) = square (limbs s) := a.2.2.trans (iteration s width factor bound)
    have loose : Loose (limbs (t.check b)) := by rw [sq];exact square_loose bound
    change limbs (repeatBody n (t.check b)) = _
    rw [ih _ wd fac loose,sq,successor]

theorem repeated (s : State) (n : Nat) (width : s.g.size = 32) (factor : s.x 9 = 19)
    (bound : Loose (limbs s)) :
    Loose (limbs (repeatBody n s)) ∧
    value (limbs (repeatBody n s)) = SignatureInput.squares (value (limbs s)) n := by
  rw [iterated s n width factor bound]
  exact field _ _ bound

theorem linked (s : State) (n : Nat) (width : s.g.size = 32) (factor : s.x 9 = 19)
    (bound : Loose (limbs s)) (count : s.x 1%half = n) (pos : 0 < n) :
    let t := repeatBody n s
    Trace s n t ∧ Exit s t ∧ t.raw 18 = s.raw 18 ∧ limbs t = iterate (limbs s) n ∧
    Loose (limbs t) ∧ value (limbs t) = SignatureInput.squares (value (limbs s)) n := by
  obtain ⟨path,stop⟩ := DeployDalekLoop.executed s n width count pos
  exact ⟨path,stop,platform s n,iterated s n width factor bound,repeated s n width factor bound⟩

theorem trace_value {s t : State} {n : Nat} (path : Trace s n t) (width : s.g.size = 32)
    (factor : s.x 9 = 19) (bound : Loose (limbs s)) (pos : 0 < s.x 1%half) :
    n = s.x 1%half ∧ Exit s t ∧ t.raw 18 = s.raw 18 ∧ limbs t = iterate (limbs s) n ∧
    Loose (limbs t) ∧ value (limbs t) = SignatureInput.squares (value (limbs s)) n := by
  obtain ⟨rfl,rfl⟩ := (DeployDalekLoop.exactTrace width rfl pos).mp path
  exact ⟨rfl,(linked s _ width factor bound rfl pos).2⟩

#print axioms field
#print axioms invariant
#print axioms iterated
#print axioms repeated
#print axioms linked
#print axioms trace_value
end Fastpq.Security.DeployDalekSquare
