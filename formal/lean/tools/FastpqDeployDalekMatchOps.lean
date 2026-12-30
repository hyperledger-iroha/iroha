import FastpqDeployDalekMatching

/-! A successful operation can only have used initialized bytes.
A paired load checks both accesses in order. A paired store extends
the memory relation after each write, including any writeback mode. -/
namespace Fastpq.Security.DeployDalekExtension
open DeployDalekDecode (Op)
open DeployDalekMachine (State load access single double op)
set_option maxHeartbeats 1000000
set_option maxRecDepth 14000

variable {s t : State}

theorem access_ok (s : State) (ld : Bool) (p n i : Nat) :
    (access s ld p n i).ok =
      (s.ok && if ld then (load s.mem p n).2 else decide (p+n ≤ s.mem.size)) := by
  cases ld with
  | false => rfl
  | true =>
    by_cases width : n = 16
    · simp only [access,width,↓reduceIte,State.vec,State.check]
    · by_cases zero : i = 31 <;>
        simp only [access,width,zero,↓reduceIte,State.put,State.base,State.check]

theorem Match.access (h : Match s t) (ld : Bool) (p n i : Nat)
    (ok : (access s ld p n i).ok = true) :
    Match (access s ld p n i) (access t ld p n i) := by
  cases ld with
  | true =>
    rw [access_ok,Bool.and_eq_true] at ok
    have eq := h.mem.load p n ok.2
    simp only [DeployDalekMachine.access,↓reduceIte,eq]
    split
    · exact (h.check _).vec _ _
    · exact (h.check _).put _ _
  | false =>
    simp only [DeployDalekMachine.access,Bool.false_eq_true,↓reduceIte,h.v,h.x]
    exact ⟨h.g,h.q,h.c,h.z,by simp only [h.ok,h.mem.size],h.mem.store _ _ _⟩

theorem Match.single (h : Match s t) (w n : Nat) (unscaled : Bool)
    (ok : (single s w n unscaled).ok = true) :
    Match (single s w n unscaled) (single t w n unscaled) := by
  simp only [DeployDalekMachine.single,h.raw] at ok ⊢
  exact h.access _ _ _ _ ok

theorem Match.twice (h : Match s t) (ld : Bool) (p n i j : Nat)
    (ok : (DeployDalekMachine.access (DeployDalekMachine.access s ld p n i) ld (p+n) n j).ok = true) :
    Match (DeployDalekMachine.access (DeployDalekMachine.access s ld p n i) ld (p+n) n j)
      (DeployDalekMachine.access (DeployDalekMachine.access t ld p n i) ld (p+n) n j) := by
  have first : (DeployDalekMachine.access s ld p n i).ok = true := by
    rw [access_ok,Bool.and_eq_true] at ok
    exact ok.1
  exact (h.access _ _ _ _ first).access _ _ _ _ ok

theorem Match.double (h : Match s t) (w n : Nat)
    (ok : (double s w n).ok = true) :
    Match (double s w n) (double t w n) := by
  by_cases mode : (w >>> 23)%4 = 2
  · simp only [DeployDalekMachine.double,h.raw,mode,↓reduceIte] at ok ⊢
    exact h.twice _ _ _ _ _ ok
  · simp only [DeployDalekMachine.double,h.raw,mode,↓reduceIte] at ok ⊢
    apply Match.base
    exact h.twice _ _ _ _ _ ok

theorem Match.op (h : Match s t) (pc w : Nat) (k : Op)
    (ok : (op pc w s k).ok = true) : Match (op pc w s k) (op pc w t k) := by
  cases k with
  | loadStore n b => exact h.single w n b ok
  | pair n => exact h.double w n ok
  | _ =>
    simp only [DeployDalekMachine.op,h.x,h.raw,h.v,h.c,h.z]
    first
    | exact h.put _ _
    | exact h.base _ _
    | exact h.vec _ _
    | exact h.check _
    | exact h.flags _ _
    | exact (h.put _ _).flags _ _

#print axioms access_ok
#print axioms Match.access
#print axioms Match.double
#print axioms Match.op
end Fastpq.Security.DeployDalekExtension
