import FastpqDeployDalekCalls

/-! The diagnostic interpreter never clears a recorded failure within
a stateful computation. This applies through direct and tail calls and
both arms of the decompression branch. Fresh frames start independent
computations, so their callers check the outgoing status explicitly. -/
namespace Fastpq.Security.DeployDalekSticky
open DeployDalekMachine (State)
open DeployDalekDecode (Op decode)
open DeployDalekCalls (Calls)
set_option maxRecDepth 18000
set_option maxHeartbeats 420000

def Sticky (call : Calls) : Prop :=
  ∀ (pc : Nat) (s : State), s.ok = false → (call pc s).ok = false

theorem required {s t : State} (sticky : s.ok = false → t.ok = false)
    (ok : t.ok = true) : s.ok = true := by
  cases h : s.ok with
  | true => rfl
  | false => exact False.elim (Bool.noConfusion ((sticky h).symm.trans ok))

theorem check (s : State) (ok : Bool) (h : s.ok = false) :
    (s.check ok).ok = false := by simp only [State.check,h,Bool.false_and]

theorem put (s : State) (i v : Nat) (h : s.ok = false) :
    (s.put i v).ok = false := by unfold State.put;split <;> exact h

theorem access (s : State) (ld : Bool) (p width i : Nat) (h : s.ok = false) :
    (DeployDalekMachine.access s ld p width i).ok = false := by
  unfold DeployDalekMachine.access
  split
  · dsimp only
    split
    · exact check s _ h
    · exact put _ _ _ (check s _ h)
  · simp only [h,Bool.false_and]

theorem single (s : State) (w width : Nat) (u : Bool) (h : s.ok = false) :
    (DeployDalekMachine.single s w width u).ok = false :=
  access _ _ _ _ _ h

theorem double (s : State) (w width : Nat) (h : s.ok = false) :
    (DeployDalekMachine.double s w width).ok = false := by
  unfold DeployDalekMachine.double
  dsimp only
  split <;> exact access _ _ _ _ _ (access s _ _ _ _ h)

theorem op (pc w : Nat) (s : State) (kind : Op) (h : s.ok = false) :
    (DeployDalekMachine.op pc w s kind).ok = false := by
  cases kind
  all_goals simp only [DeployDalekMachine.op]
  all_goals
    first
    | exact h
    | exact put s _ _ h
    | exact check s _ h
    | exact single s _ _ _ h
    | exact double s _ _ h

theorem invoke {call : Calls} (hc : Sticky call) (pc w : Nat) (s : State)
    (h : s.ok = false) : (DeployDalekCalls.invoke call pc w s).ok = false := by
  have frame : (if w >>> 26 == 37 then s.put 30 (pc+4) else s).ok = false := by
    split
    · exact put _ _ _ h
    · exact h
  exact check _ _ (hc _ _ frame)

theorem next {call : Calls} (hc : Sticky call) (pc w : Nat) (s : State)
    (h : s.ok = false) : (DeployDalekCalls.next call pc w s).ok = false := by
  unfold DeployDalekCalls.next
  cases decode w
  all_goals first | exact invoke hc pc w s h | exact h | exact op pc w s _ h

private theorem fold {call : Calls} (hc : Sticky call) (pc : Nat) (ws : List (Nat × Nat))
    (s : State) (h : s.ok = false) :
    (ws.foldl (fun t (w,i) => DeployDalekCalls.next call (pc+4*i) w t) s).ok = false := by
  induction ws generalizing s with
  | nil => exact h
  | cons wi ws ih =>
    obtain ⟨w,i⟩ := wi
    exact ih _ (next hc (pc+4*i) w s h)

theorem block {call : Calls} (hc : Sticky call) (pc : Nat) (ws : List Nat)
    (s : State) (h : s.ok = false) :
    (DeployDalekCalls.block call pc ws s).ok = false :=
  fold hc pc ws.zipIdx s h

theorem noneLeft : Sticky DeployDalekCalls.noneLeft := fun _ s => check s false

theorem before (s : State) (h : s.ok = false) :
    (DeployDalekCalls.before s).ok = false := block noneLeft _ _ s h

theorem body (s : State) (h : s.ok = false) :
    (DeployDalekCalls.body s).ok = false := block noneLeft _ _ s h

theorem repeatBody (n : Nat) (s : State) (h : s.ok = false) :
    (DeployDalekCalls.repeatBody n s).ok = false := by
  induction n generalizing s with
  | zero => exact h
  | succ n ih =>
    rw [DeployDalekCalls.repeatBody]
    exact ih _ (check _ _ (body s h))

theorem squares (s : State) (h : s.ok = false) :
    (DeployDalekCalls.squares s).ok = false :=
  block noneLeft _ _ _ (repeatBody _ _ (check _ _ (before s h)))

theorem leaves : Sticky DeployDalekCalls.leaves := by
  intro pc s h
  unfold DeployDalekCalls.leaves
  split
  · exact block noneLeft _ _ s h
  split
  · exact block noneLeft _ _ s h
  split
  · exact block noneLeft _ _ s h
  split
  · exact block noneLeft _ _ s h
  split
  · exact squares s h
  · exact noneLeft pc s h

theorem fields : Sticky DeployDalekCalls.fields := by
  intro pc s h
  unfold DeployDalekCalls.fields
  split
  · exact block leaves _ _ s h
  split
  · exact block leaves _ _ s h
  · exact leaves pc s h

theorem ratio : Sticky DeployDalekCalls.ratio := by
  intro pc s h
  unfold DeployDalekCalls.ratio
  split
  · exact block fields _ _ s h
  · exact fields pc s h

theorem curve : Sticky DeployDalekCalls.curve := by
  intro pc s h
  unfold DeployDalekCalls.curve
  split
  · exact block ratio _ _ s h
  · exact ratio pc s h

theorem start (s : State) (h : s.ok = false) :
    (DeployDalekCalls.start s).ok = false :=
  block curve _ _ s h

theorem finish (s : State) (h : s.ok = false) :
    (DeployDalekCalls.finish s).ok = false := by
  unfold DeployDalekCalls.finish
  dsimp only
  apply block curve
  split
  · exact next curve _ _ s h
  · exact block curve _ _ s h

theorem compareXY (s : State) (h : s.ok = false) :
    (DeployDalekCalls.compareXY s).ok = false :=
  block fields _ _ s h

theorem conclude (s : State) (h : s.ok = false) :
    (DeployDalekCalls.conclude s).ok = false :=
  block fields _ _ s h

theorem inspect (input s : State) (h : s.ok = false) :
    DeployDalekCalls.inspect input s = none := by
  simp only [DeployDalekCalls.inspect,conclude s h,Bool.false_eq_true,false_and,and_false,↓reduceIte]

theorem diagnostic (key : NoritoProof.Bytes) (h : (DeployDalekCalls.decompressed key).ok = false) :
    DeployDalekCalls.diagnostic key = none := by
  simp only [DeployDalekCalls.diagnostic,h,Bool.false_eq_true,false_and,and_false,↓reduceIte]

#print axioms required
#print axioms access
#print axioms op
#print axioms invoke
#print axioms next
#print axioms block
#print axioms repeatBody
#print axioms squares
#print axioms leaves
#print axioms fields
#print axioms ratio
#print axioms curve
#print axioms start
#print axioms finish
#print axioms compareXY
#print axioms conclude
#print axioms inspect
#print axioms diagnostic
end Fastpq.Security.DeployDalekSticky
