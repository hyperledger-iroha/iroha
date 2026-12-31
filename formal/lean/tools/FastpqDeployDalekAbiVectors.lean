import FastpqDeployDalekCalls

/-! The vector register bank keeps its length for arbitrary starting
widths. Vector writes use setIfInBounds, and no instruction or linked
callee replaces the bank with an array of a different length. -/
namespace Fastpq.Security.DeployDalekAbi
open DeployDalekMachine (State)
open DeployDalekDecode (Op decode)
open DeployDalekCalls (Calls)
set_option maxRecDepth 18000
set_option maxHeartbeats 550000

def QWidth (call : Calls) : Prop := ∀ pc s, (call pc s).q.size = s.q.size

theorem putQ (s : State) (i x : Nat) : (s.put i x).q.size = s.q.size := by
  unfold State.put
  split <;> rfl

theorem vecQ (s : State) (i x : Nat) : (s.vec i x).q.size = s.q.size :=
  Array.size_setIfInBounds

theorem accessQ (s : State) (ld : Bool) (p width i : Nat) :
    (DeployDalekMachine.access s ld p width i).q.size = s.q.size := by
  unfold DeployDalekMachine.access
  split
  · dsimp only
    split
    · exact vecQ _ _ _
    · exact putQ _ _ _
  · rfl

theorem singleQ (s : State) (w width : Nat) (u : Bool) :
    (DeployDalekMachine.single s w width u).q.size = s.q.size :=
  accessQ _ _ _ _ _

theorem doubleQ (s : State) (w width : Nat) :
    (DeployDalekMachine.double s w width).q.size = s.q.size := by
  unfold DeployDalekMachine.double
  dsimp only
  split <;> exact (accessQ _ _ _ _ _).trans (accessQ s _ _ _ _)

theorem opQ (pc w : Nat) (s : State) (kind : Op) :
    (DeployDalekMachine.op pc w s kind).q.size = s.q.size := by
  cases kind
  all_goals simp only [DeployDalekMachine.op]
  all_goals
    first
    | exact putQ s _ _
    | exact vecQ s _ _
    | exact singleQ s _ _ _
    | exact doubleQ s _ _
    | rfl

theorem invokeQ {call : Calls} (h : QWidth call) (pc w : Nat) (s : State) :
    (DeployDalekCalls.invoke call pc w s).q.size = s.q.size := by
  have a : (if w >>> 26 == 37 then s.put 30 (pc+4) else s).q.size = s.q.size := by
    split
    · exact putQ s _ _
    · rfl
  exact (h (GuardControl.target pc w) _).trans a

theorem nextQ {call : Calls} (h : QWidth call) (pc w : Nat) (s : State) :
    (DeployDalekCalls.next call pc w s).q.size = s.q.size := by
  unfold DeployDalekCalls.next
  cases decode w
  all_goals first | exact invokeQ h pc w s | exact opQ pc w s _ | rfl

private theorem foldQ {call : Calls} (h : QWidth call) (pc : Nat)
    (ws : List (Nat × Nat)) (s : State) :
    (ws.foldl (fun t (w,i) => DeployDalekCalls.next call (pc+4*i) w t) s).q.size =
      s.q.size := by
  induction ws generalizing s with
  | nil => rfl
  | cons wi ws ih =>
    obtain ⟨w,i⟩ := wi
    exact (ih _).trans (nextQ h (pc+4*i) w s)

theorem blockQ {call : Calls} (h : QWidth call) (pc : Nat) (ws : List Nat) (s : State) :
    (DeployDalekCalls.block call pc ws s).q.size = s.q.size :=
  foldQ h pc ws.zipIdx s

theorem noneLeftQ : QWidth DeployDalekCalls.noneLeft := fun _ _ => rfl

theorem beforeQ (s : State) : (DeployDalekCalls.before s).q.size = s.q.size :=
  blockQ noneLeftQ _ _ s

theorem bodyQ (s : State) : (DeployDalekCalls.body s).q.size = s.q.size :=
  blockQ noneLeftQ _ _ s

private def Same (s t : State) := t.q.size = s.q.size

private theorem Same.trans {s t u : State} (f : Same s t) (g : Same t u) : Same s u :=
  Eq.trans g f

private theorem Same.checked {s t : State} (f : Same s t) (b : Bool) : Same s (t.check b) := f

private theorem iteration (s : State) (n : Nat) :
    Same s (DeployDalekCalls.repeatBody n s) := by
  induction n generalizing s with
  | zero => exact Eq.refl _
  | succ n ih =>
    have k : Same s (DeployDalekCalls.body s) := bodyQ s
    rw [DeployDalekCalls.repeatBody]
    exact (k.checked _).trans (ih _)

theorem repeatQ (n : Nat) (s : State) :
    (DeployDalekCalls.repeatBody n s).q.size = s.q.size := iteration s n

private theorem last (s : State) (pc : Nat) (ws : List Nat) :
    Same s (DeployDalekCalls.block DeployDalekCalls.noneLeft pc ws s) :=
  blockQ noneLeftQ _ _ s

theorem squaresQ (s : State) : (DeployDalekCalls.squares s).q.size = s.q.size := by
  have k : Same s (DeployDalekCalls.before s) := beforeQ s
  change Same s (DeployDalekCalls.squares s)
  unfold DeployDalekCalls.squares
  exact ((k.checked _).trans (iteration _ _)).trans (last _ _ _)

theorem leavesQ : QWidth DeployDalekCalls.leaves := by
  intro pc s
  unfold DeployDalekCalls.leaves
  split
  · exact blockQ noneLeftQ _ _ s
  split
  · exact blockQ noneLeftQ _ _ s
  split
  · exact blockQ noneLeftQ _ _ s
  split
  · exact blockQ noneLeftQ _ _ s
  split
  · exact squaresQ s
  · exact noneLeftQ pc s

theorem fieldsQ : QWidth DeployDalekCalls.fields := by
  intro pc s
  unfold DeployDalekCalls.fields
  split
  · exact blockQ leavesQ _ _ s
  split
  · exact blockQ leavesQ _ _ s
  · exact leavesQ pc s

theorem ratioQ : QWidth DeployDalekCalls.ratio := by
  intro pc s
  unfold DeployDalekCalls.ratio
  split
  · exact blockQ fieldsQ _ _ s
  · exact fieldsQ pc s

theorem curveQ : QWidth DeployDalekCalls.curve := by
  intro pc s
  unfold DeployDalekCalls.curve
  split
  · exact blockQ ratioQ _ _ s
  · exact ratioQ pc s

theorem startQ (s : State) : (DeployDalekCalls.start s).q.size = s.q.size :=
  blockQ curveQ _ _ s

theorem finishQ (s : State) : (DeployDalekCalls.finish s).q.size = s.q.size := by
  unfold DeployDalekCalls.finish
  dsimp only
  rw [blockQ curveQ]
  split
  · exact nextQ curveQ _ _ s
  · exact blockQ curveQ _ _ s

theorem compareQ (s : State) : (DeployDalekCalls.compareXY s).q.size = s.q.size :=
  blockQ fieldsQ _ _ s

theorem concludeQ (s : State) : (DeployDalekCalls.conclude s).q.size = s.q.size :=
  blockQ fieldsQ _ _ s

theorem decompressQ (s : State) :
    (DeployDalekCalls.finish (DeployDalekCalls.start s)).q.size = s.q.size :=
  (finishQ _).trans (startQ s)

theorem smallQ (s : State) :
    (DeployDalekCalls.conclude (DeployDalekCalls.compareXY s)).q.size = s.q.size :=
  (concludeQ _).trans (compareQ s)

#print axioms accessQ
#print axioms opQ
#print axioms invokeQ
#print axioms blockQ
#print axioms repeatQ
#print axioms squaresQ
#print axioms startQ
#print axioms finishQ
#print axioms compareQ
#print axioms concludeQ
#print axioms decompressQ
#print axioms smallQ
end Fastpq.Security.DeployDalekAbi
