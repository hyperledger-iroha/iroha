import FastpqCarriedSwitchDispatch

/-! Execute the common epilogue from its own entry, conditional on the
intervening arm restoring the supplied frame and callee registers.
X0 and X1 are whatever the arm supplies. -/
namespace Fastpq.Security.CarriedNative.Switch
open GuardSave (CPU set)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 780000
set_option maxRecDepth 15000

structure Returned (a c d : CPU) : Prop where
  pc : d.pc = (a.reg 30).toNat
  sp : d.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 30 → d.reg i = a.reg i
  mem : d.mem = c.mem
  x0 : d.reg 0 = c.reg 0
  x1 : d.reg 1 = c.reg 1

private def restored (a c : CPU) : CPU :=
  let r := set (set c.reg 29 (a.reg 29)) 30 (a.reg 30)
  ⟨a.sp,(a.reg 30).toNat,set (set r 20 (a.reg 20)) 19 (a.reg 19),c.mem⟩

variable {disk : Stack} {s h p : Nat} {a b c : CPU}

private theorem pop (call : Called s p a b) (mem : c.mem = b.mem) (stack : c.sp = b.sp)
    (fits : p+64 < 2^64) : closing.foldl step c = restored a c := by
  let hi := set (set c.reg 29 (load c.mem (c.sp+48))) 30 (load c.mem (c.sp+56))
  let lo := set (set hi 20 (load c.mem (c.sp+32))) 19 (load c.mem (c.sp+40))
  change CPU.mk ((c.sp+64)%2^64) (load c.mem (c.sp+56)).toNat lo c.mem = _
  unfold lo hi restored
  rw [mem,stack,call.sp,Nat.mod_eq_of_lt fits,call.saved30,call.saved29,call.saved20,call.saved19,
    call.stack]

theorem returned (ok : check disk = true) (img : Image disk c.mem h s) (call : Called s p a b)
    (pc : c.pc = s+0x107d7ed40) (mem : c.mem = b.mem) (stack : c.sp = b.sp)
    (regs : ∀ i, 19 ≤ i → i ≤ 30 → c.reg i = b.reg i) (fits : p+64 < 2^64) :
    ∃ d, leave s c = some d ∧ Returned a c d := by
  have rd : DeployFile.instructions c.mem s c.pc 4 = some epilogue := by
    rw [pc];exact (fetched ok img).2.1
  refine ⟨restored a c,?_,rfl,rfl,?_,rfl,rfl,rfl⟩
  · rw [leave,folded rd decoded.2,pop call mem stack fits]
  · intro i lo hi
    simp only [restored,GuardSave.set]
    split
    · next e => rw [e]
    split
    · next e => rw [e]
    split
    · next e => rw [e]
    split
    · next e => rw [e]
    exact (regs i lo hi).trans (call.regs i (by omega) (by omega))

#print axioms returned
end Fastpq.Security.CarriedNative.Switch
