import FastpqCarriedWrap
import FastpqCarriedSwitch
import FastpqCarriedScanned

/-! The validator wrapper, table dispatch, Ed25519 arm and both returns
on the same stack. Invalid keys reach the error-construction block,
whose allocations are outside this slice. -/
namespace Fastpq.Security.CarriedNative.Validator
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
set_option maxHeartbeats 850000
set_option maxRecDepth 18000

structure Checked (disk : Stack) : Prop where
  wrap : Wrap.check disk = true
  dispatch : Switch.check disk = true
  scan : Scan.check disk = true

def Path (s : Nat) (a z : CPU) : Prop :=
  ∃ b c d e, Wrap.run s a = some b ∧ Switch.run s b = some c ∧ Scan.run s c = some d ∧
    Switch.leave s d = some e ∧ Wrap.leave s e = some z

def Valid (a : CPU) :=
  a.reg 2 = 32 ∧ ∃ b ∈ get a.mem (a.reg 1).toNat 32, b ≠ 0

structure Returned (f : Nat) (a z : CPU) : Prop where
  pc : z.pc = (a.reg 30).toNat
  sp : z.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 30 → z.reg i = a.reg i
  outside : ∀ i, i < f ∨ f+264 ≤ i → z.mem i = a.mem i
  status : load z.mem a.sp = 0xfffffffffffffffe

theorem executed {disk : Stack} {s h f : Nat} {a : CPU}
    (ok : Checked disk) (img : Image disk a.mem h s) (pc : a.pc = s+0x109e31230)
    (stack : a.sp = f+256) (fits : f+1056 < 2^64)
    (away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512)
    (alg : a.reg 0 = 0) (dest : a.reg 8 = a.sp.toUInt64)
    (bound : a.reg 2 = 32 → (a.reg 1).toNat+32 ≤ 2^64)
    (clear : (a.reg 1).toNat+32 ≤ f ∨ f+1056 ≤ (a.reg 1).toNat) :
    ∃ z, Path s a z ∧ ((Valid a ∧ Returned f a z) ∨
      (¬Valid a ∧ z.pc = s+0x109e31258 ∧ z.reg 0 = Scan.error s ∧ z.reg 1 = 38)) := by
  obtain ⟨b,w,first⟩ := Wrap.invoked (p:=f+80) ok.wrap img pc stack (by omega) (by omega) dest
  have ib : Image disk b.mem h s :=
    PayloadNative.image img (fun i l u => first.outside i (by omega))
  obtain ⟨c,x,second⟩ := Switch.invoked (p:=f+16) ok.dispatch ib first.pc first.sp
    (by omega) (by omega) (first.x0.trans alg)
  have ic : Image disk c.mem h s :=
    PayloadNative.image ib (fun i l u => second.outside i (by omega))
  have x19 := second.x19.trans first.x1
  have x2 := second.x2.trans first.x2
  have read : get c.mem (a.reg 1).toNat 32 = get a.mem (a.reg 1).toNat 32 :=
    PayloadNative.read fun i l u =>
      (second.outside i (by omega)).trans (first.outside i (by omega))
  have equiv : Scan.Valid c ↔ Valid a := by unfold Scan.Valid Valid;rw [x19,x2,read]
  obtain ⟨d,y,test⟩ := Scan.executed ok.scan ic second.pc
    (fun eq => by rw [x19];exact bound (x2.symm.trans eq))
  have idisk : Image disk d.mem h s := test.mem.symm ▸ ic
  obtain ⟨e,back,res⟩ := Switch.returned ok.dispatch idisk second test.pc test.mem test.sp
    test.regs (by omega)
  have ie : Image disk e.mem h s := res.mem.symm ▸ idisk
  have ret : e.pc = s+0x109e31254 := by
    have lim := img.layout.fits
    rw [res.pc,first.lr,GuardPowerBytes.repr (by omega)]
  have e_mem : e.mem = c.mem := res.mem.trans test.mem
  by_cases good : e.reg 0 = 0
  · obtain ⟨z,leave,done⟩ := Wrap.returned ok.wrap ie first ret
      (fun i l => by rw [e_mem];exact second.outside i (by omega))
      res.sp res.regs (by omega) (by omega) good
    have v := equiv.mp (test.success.mp (res.x0.symm.trans good))
    refine ⟨z,⟨b,c,d,e,w,x,y,back,leave⟩,.inl ⟨v,done.pc,done.sp,done.regs,?_,done.status⟩⟩
    intro i outside
    rw [done.outside i (by omega),e_mem,second.outside i (by omega),first.outside i (by omega)]
  · have n : ¬Scan.Valid c := fun v => good (res.x0.trans (test.success.mpr v))
    exact ⟨_,⟨b,c,d,e,w,x,y,back,Wrap.refused ok.wrap ie ret good⟩,
      .inr ⟨fun v => n (equiv.mpr v),rfl,res.x0.trans (test.failure n),res.x1.trans test.x1⟩⟩

#print axioms executed
end Fastpq.Security.CarriedNative.Validator
