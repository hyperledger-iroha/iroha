import FastpqDeployDalekPackCode
import FastpqDeployDalekMemory

/-! The destination pointer survives every operation. All updates are
to caller-saved registers and the thirty-two addresses based on X8. -/
namespace Fastpq.Security.DeployDalekPack
open DeployDalekMachine (State Mem size)
open DeployDalekMemory (storeSize)
open DeployDalekCalls (preserved)
set_option maxRecDepth 12000
set_option maxHeartbeats 500000

def safeDest (a : Action) : Bool :=
  match a with
  | .put d _ | .get d _ => decide (8 < d.val ∧ d.val < 18)
  | .pair d e _ => decide (8 < d.val ∧ d.val < 18 ∧ 8 < e.val ∧ e.val < 18)
  | _ => true

theorem same (a : Action) (s : View) (h : safeDest a) (i : Nat) (lo : i ≤ 8 ∨ 18 ≤ i) :
    (tick s a).r i = s.r i := by
  cases a with
  | put d f | get d f =>
    simp only [safeDest,decide_eq_true_eq] at h
    simp only [tick,View.set,View.get,show i ≠ d.val by omega,↓reduceIte]
  | pair d e k =>
    simp only [safeDest,decide_eq_true_eq] at h
    simp only [tick,View.set,View.get,show i ≠ d.val by omega,show i ≠ e.val by omega,↓reduceIte]
  | _ => rfl

theorem kept (xs : List Row) (s : View) (h : xs.all (fun r => safeDest r.act))
    (i : Nat) (lo : i ≤ 8 ∨ 18 ≤ i) : (xs.foldl action s).r i = s.r i := by
  induction xs generalizing s with
  | nil => rfl
  | cons r xs ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    rw [List.foldl_cons,ih _ h.2]
    exact same _ _ h.1 i lo

theorem dests : reduceOps.all (fun r => safeDest r.act) = true ∧
    emitOps.all (fun r => safeDest r.act) = true := by exact ⟨rfl,rfl⟩

def outOnly : Action → Bool
  | .put _ _ | .ret => true
  | .byte _ k => decide (k < 32)
  | _ => false

theorem emitSafe (xs : List Row) (s : View) (h : xs.all (fun r => safeDest r.act))
    (digits : xs.all (fun r => outOnly r.act)) (ok : s.ok)
    (fits : s.r 8+32 ≤ s.m.size) (safe : s.r 8+32 ≤ size) :
    (xs.foldl action s).ok = true := by
  induction xs generalizing s with
  | nil => exact ok
  | cons r xs ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h digits
    have same8 : (action s r).r 8 = s.r 8 := same _ _ h.1 8 (by decide)
    rw [List.foldl_cons]
    apply ih _ h.2 digits.2
    · have d := digits.1
      unfold action
      cases heq : r.act with
      | byte n k =>
        simp only [heq,outOnly,decide_eq_true_eq] at d
        simp only [tick,ok,Bool.true_and,decide_eq_true_eq,Nat.mod_eq_of_lt (by omega : s.r 8+k < size)]
        omega
      | put _ _ | ret => exact ok
      | _ => simp [heq,outOnly] at d
    · rw [same8]
      have d := digits.1
      unfold action
      cases heq : r.act <;> simp only [heq,outOnly] at d <;>
        simp only [tick,View.set,View.get,storeSize] <;> exact fits
    · rw [same8]; exact safe

theorem restoredOf (s t : State) (eq : project t = emitOps.foldl action (reduceOps.foldl action (project s)))
    (align : s.sp%16 = 0) : preserved s t = true := by
  have sameReg (i : Nat) (hi : 18 ≤ i) : t.raw i = s.raw i := by
    change (project t).r i = _
    rw [eq,kept _ _ dests.2 _ (Or.inr hi),kept _ _ dests.1 _ (Or.inr hi)]
    rfl
  simp only [preserved,Bool.and_eq_true,beq_iff_eq,List.all_eq_true]
  refine ⟨⟨(sameReg 31 (by decide)).symm,align⟩,?_⟩
  intro i _
  simp only [State.x,sameReg _ (by omega : 18 ≤ 18+i)]

theorem restored (s : State) (regs : s.g.size = 32) (align : s.sp%16 = 0) :
    preserved s (run s) = true := restoredOf s (run s) (view s regs).2 align

#print axioms emitSafe
#print axioms restored
end Fastpq.Security.DeployDalekPack
