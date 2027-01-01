import FastpqDeployFlowStore

/-! Recover the saved frame on both early exits. The identity comparison
also copies the indirect return pointer into X8 before it branches. -/
namespace Fastpq.Security.DeployFlow.ReturnPath.Early
open DeployPreserve (describe_frame)
open DeployAdmission
open DeployMach (fileSize)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployVerify (Work)
open DeployConsumerFrame (Intact)
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 1100000
set_option maxRecDepth 26000
noncomputable section

variable {disk : Stack} {s cache : Nat} {a b : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash}

theorem frame (ok : DeployAdmission.check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg) (u : Work)
    (step : screen s u a = some b) :
    Intact a.mem (a.sp-480) a.reg b.mem ∧
      (b.pc = pc s 872 → b.reg 8 = a.reg 8) := by
  obtain ⟨d,desc,regs,idisk,rd,buf⟩ := opened ok l img ready pos args
  have deep := args.frame.deep
  have intact := describe_frame desc (by omega)
  have ka : (d.reg 23).toNat+32 ≤ d.sp-2576 ∨ d.sp+528 ≤ (d.reg 23).toNat := buf.keyApart
  obtain ⟨c,exe,v,next⟩ := validator_decision idisk ok regs.position buf.frame.deep regs.x19
    buf.keyFits (by omega) buf.key u.first u.second
  rw [screen,desc,Option.bind_some,exe,Option.bind_some] at step
  by_cases branch : c.pc = pc s 297
  case neg =>
    rw [DeployPhysical.otherwise branch] at step
    rw [← Option.some.inj step]
    have ds := regs.stack
    refine ⟨fun i lo hi => (v.outside i (by omega)).trans (intact i lo hi),?_⟩
    intro pos872
    split at next <;> unfold pc at next pos872 <;> omega
  rw [DeployStrictExit.selected branch] at step
  have dc : Preserved (savedArgs d) c := by
    intro i hi
    change i < d.sp-2576 ∨ d.sp+528 ≤ i at hi
    exact v.outside i (by omega)
  have ic : Image disk c.mem (c.sp-1216) s := by
    rw [v.stack]
    exact (preserved (a:=savedArgs d) ok l rd buf.frame dc).2 idisk
  have len := (v.kept 20 (by decide) (by decide) (by decide) (by decide) (by decide)).trans regs.x20
  have fp : c.reg 29 = (c.sp+512).toUInt64 := by
    rw [v.kept 29 (by decide) (by decide) (by decide) (by decide) (by decide),regs.x29,v.stack]
  have x26 : c.reg 26 = (c.sp+123).toUInt64 := by
    rw [v.kept 26 (by decide) (by decide) (by decide) (by decide) (by decide),regs.x26,v.stack]
  have x22 : c.reg 22 = d.reg 22 := v.kept 22 (by decide) (by decide) (by decide) (by decide) (by decide)
  have fit : (d.reg 22).toNat+64 < 2^64 := buf.frame.sigFits
  have sep : (d.reg 22).toNat+64 ≤ d.sp-2576 ∨ d.sp+528 ≤ (d.reg 22).toNat := buf.frame.sigApart
  have bytes : WideStack.get c.mem (c.reg 22).toNat 64 = sig := by
    rw [x22,copied dc sep]
    exact buf.signature
  have stk := v.stack
  obtain ⟨z,cmp,e⟩ := compared ic ok branch len fp x26 (by rw [stk]; exact buf.frame.room)
    (by rw [x22]; omega) (by rw [x22,stk]; omega) (widths args).2 bytes
  have ds := regs.stack
  rw [Option.some.inj (step.symm.trans cmp)]
  refine ⟨?_,fun _ => e.x8.trans (v.x27.trans regs.x8)⟩
  intro i lo hi
  rw [e.outside i (by omega),v.outside i (by omega)]
  exact intact i lo hi

#print axioms frame
end
end Fastpq.Security.DeployFlow.ReturnPath.Early
