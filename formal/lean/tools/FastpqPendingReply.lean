import FastpqCarriedAdmission

/-! Relate the platform copy result to the pending block in the
writer's frame. The platform entry is at relative PC zero. -/
namespace Fastpq.Security.PendingCopy.Reply
open GuardSave (CPU)
open ImportMemory (copy)
open PayloadNative (Lower)
open PayloadNative.Middle (Issued Reply used)
set_option maxHeartbeats 500000
set_option maxRecDepth 14000

/-- Incoming Q0 and flags are dead on these paths. -/
def state (call : CPU) : PlatformCPU.State :=
  ⟨0,(call.reg 0).toNat,(call.reg 1).toNat,(call.reg 2).toNat,
    (call.reg 3).toNat,(call.reg 6).toNat,0,call.sp,(call.reg 30).toNat,false,false,call.mem⟩

/-- Project the return to the caller. The other volatile registers are
dead in the continuation and use their incoming values as placeholders.
No preservation of those registers by the platform code is claimed. -/
def restore (call : CPU) (r : PlatformCPU.Result) : CPU :=
  {call with pc := r.pc,sp := r.sp,mem := r.mem,reg := GuardSave.set call.reg 0 r.x0.toUInt64}

theorem returned {s : Nat} {b call : CPU} (x : Issued s b call)
    (away : b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp)
    (bound : used b ≤ 128) (kp sigp tx : UInt64) :
    let t := state call
    let r : PlatformCPU.Result := ⟨t.lr,t.sp,t.x0,copy t.mem t.x0 t.x1 t.x2⟩
    Reply call (restore call r) ∧ Lower kp sigp tx b.sp call (restore call r) := by
  have quiet : ImportMemory.Outside call.mem
      (copy call.mem (call.reg 0).toNat (call.reg 1).toNat (call.reg 2).toNat)
      (call.reg 0).toNat (call.reg 2).toNat := ImportMemory.outside _ _ _ _
  have sep : (call.reg 1).toNat+(call.reg 2).toNat ≤ (call.reg 0).toNat := by
    rw [x.x0,x.x1,x.x2]
    omega
  refine ⟨⟨rfl,rfl,?_,ImportMemory.copied _ _ _ _ (.inl sep),fun i _ h => quiet i h,?_⟩,?_⟩
  · intro i lo _
    simp only [restore,GuardSave.set,show i ≠ 0 by omega,↓reduceIte]
  · intro i lo hi
    rw [x.pc] at lo hi
    exact quiet i (by rw [x.x0,x.x2];omega)
  · intro i hi _
    exact quiet i (Or.inl (by rw [x.x0];omega))

#print axioms returned
end Fastpq.Security.PendingCopy.Reply
