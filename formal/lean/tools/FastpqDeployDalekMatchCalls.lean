import FastpqDeployDalekMatchOps
import FastpqDeployDalekSticky

/-! Extending initialized memory preserves each successful path.
The sticky error property allows us to infer success of each prefix
from the final check, including across a nested call or loop. -/
namespace Fastpq.Security.DeployDalekExtension
open DeployDalekMachine (Mem State size half load write)
open DeployDalekCalls
open DeployDalekSticky (Sticky)
open DeployDalekWords (powLast powLastEntry)
open DeployWords (decompress decompressEntry smallOrder smallOrderEntry)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 1400000

variable {s t u v : State} {call : Calls}

def Stable (call : Calls) :=
  ∀ {s t : State} (pc : Nat), Match s t → (call pc s).ok = true → Match (call pc s) (call pc t)

theorem prior {x y : Bool} (bad : x = false → y = false) (ok : y = true) : x = true := by
  cases h : x
  · exact Bool.noConfusion ((bad h).symm.trans ok)
  · rfl

theorem Match.invoke (h : Match s t) (stable : Stable call) (pc w : Nat)
    (ok : (DeployDalekCalls.invoke call pc w s).ok = true) :
    Match (DeployDalekCalls.invoke call pc w s) (DeployDalekCalls.invoke call pc w t) := by
  let frame (u : State) := if w >>> 26 == 37 then u.put 30 (pc+4) else u
  let dst := GuardControl.target pc w
  have m : Match (frame s) (frame t) := by
    unfold frame
    split
    · exact h.put _ _
    · exact h
  have valid : (call dst (frame s)).ok = true := (Bool.and_eq_true_iff.mp ok).1
  have r := stable dst m valid
  change Match ((call dst (frame s)).check (DeployDalekCalls.preserved (frame s) (call dst (frame s))))
    ((call dst (frame t)).check (DeployDalekCalls.preserved (frame t) (call dst (frame t))))
  rw [m.preserved r]
  exact r.check _

theorem Match.next (h : Match s t) (stable : Stable call) (pc w : Nat)
    (ok : (DeployDalekCalls.next call pc w s).ok = true) :
    Match (DeployDalekCalls.next call pc w s) (DeployDalekCalls.next call pc w t) := by
  unfold DeployDalekCalls.next at ok ⊢
  cases k : DeployDalekDecode.decode w <;> rw [k] at ok
  case bl | tail => exact h.invoke stable _ _ ok
  case ret => exact h
  all_goals exact h.op pc w _ ok

def roll (call : Calls) (pc : Nat) (xs : List (Nat × Nat)) (s : State) :=
  xs.foldl (fun t (w,i) => next call (pc+4*i) w t) s

theorem failed (sticky : Sticky call) (pc : Nat) (xs : List (Nat × Nat)) (bad : s.ok = false) :
    (roll call pc xs s).ok = false := by
  induction xs generalizing s with
  | nil => exact bad
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    exact ih (DeployDalekSticky.next sticky (pc+4*i) w s bad)

theorem Match.roll (h : Match s t) (sticky : Sticky call) (stable : Stable call)
    (pc : Nat) (xs : List (Nat × Nat)) (ok : (DeployDalekExtension.roll call pc xs s).ok = true) :
    Match (DeployDalekExtension.roll call pc xs s) (DeployDalekExtension.roll call pc xs t) := by
  induction xs generalizing s t with
  | nil => exact h
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    have ok' : (DeployDalekCalls.next call (pc+4*i) w s).ok = true :=
      prior (failed sticky pc xs) ok
    exact ih (h.next stable _ _ ok') ok

theorem Match.block (h : Match s t) (sticky : Sticky call) (stable : Stable call)
    (pc : Nat) (ws : List Nat) (ok : (DeployDalekCalls.block call pc ws s).ok = true) :
    Match (DeployDalekCalls.block call pc ws s) (DeployDalekCalls.block call pc ws t) :=
  h.roll sticky stable pc ws.zipIdx ok

theorem Stable.noneLeft : Stable DeployDalekCalls.noneLeft :=
  fun _ h _ => h.check false

theorem Match.leaf (h : Match s t) (pc : Nat) (ws : List Nat)
    (ok : (DeployDalekCalls.block noneLeft pc ws s).ok = true) :
    Match (DeployDalekCalls.block noneLeft pc ws s) (DeployDalekCalls.block noneLeft pc ws t) :=
  h.block DeployDalekSticky.noneLeft Stable.noneLeft _ _ ok

theorem Match.repeat (h : Match s t) (n : Nat) (ok : (repeatBody n s).ok = true) :
    Match (repeatBody n s) (repeatBody n t) := by
  induction n generalizing s t with
  | zero => exact h
  | succ n ih =>
    simp only [repeatBody] at ok ⊢
    have step := prior (DeployDalekSticky.repeatBody n
      ((body s).check ((body s).z == (n == 0)))) ok
    have valid : (body s).ok = true := (Bool.and_eq_true_iff.mp step).1
    have m : Match (body s) (body t) :=
      h.leaf (powLastEntry+20) ((powLast.drop 5).take 79) valid
    rw [← m.z]
    exact ih (m.check _) ok

theorem Match.squares (h : Match s t) (ok : (DeployDalekCalls.squares s).ok = true) :
    Match (DeployDalekCalls.squares s) (DeployDalekCalls.squares t) := by
  let n := s.x 1%half
  let check := (n != 0 && decide (n ≤ 100))
  let a := (before s).check check
  have endOK : (repeatBody n a).ok = true :=
    prior (DeployDalekSticky.block DeployDalekSticky.noneLeft (powLastEntry+340) (powLast.drop 85) _) ok
  have valid : (before s).ok = true := (Bool.and_eq_true_iff.mp
    (prior (DeployDalekSticky.repeatBody n a) endOK)).1
  have m : Match (before s) (before t) := h.leaf powLastEntry (powLast.take 5) valid
  have r := (m.check check).repeat n endOK
  unfold DeployDalekCalls.squares
  rw [← h.x 1]
  exact r.leaf _ _ ok

#print axioms Match.invoke
#print axioms Match.next
#print axioms Match.block
#print axioms Match.repeat
#print axioms Match.squares
end Fastpq.Security.DeployDalekExtension
