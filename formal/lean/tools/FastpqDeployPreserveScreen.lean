import FastpqDeployAdmissionAdvance
import FastpqDeployConsumerFrame

/-! The dispatcher and the fixed-width adapter save the same six pairs
at the top of the incoming stack. The dispatcher reserves 48 extra bytes
below those pairs. Neither the nested validator nor the overlapping stores
for the identity comparison reach the upper 96 bytes. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission
open DeployMach (fileSize)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployVerify (Work)
open DeployConsumerFrame (Intact save)
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 1100000
set_option maxRecDepth 26000
noncomputable section

variable {disk : Stack} {s cache : Nat} {a b : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash}

theorem saved_eq (a : CPU) (depth : 480 ≤ a.sp) :
    Descriptor.saved a = save a.mem (a.sp-480) a.reg := by
  unfold Descriptor.saved
  rw [show a.sp-96 = a.sp-480+384 by omega]
  rfl

private theorem hit {α : Type} {x : Option α} {y : α} {p : Prop} [Decidable p]
    (ok : (if p then x else none) = some y) : x = some y := by
  split at ok
  · exact ok
  · contradiction

theorem describe_frame (step : describe s a = some b) (depth : 480 ≤ a.sp) :
    Intact a.mem (a.sp-480) a.reg b.mem := by
  unfold describe at step
  obtain ⟨_,_,r⟩ := Option.bind_eq_some_iff.mp (hit step)
  obtain ⟨_,_,t⟩ := Option.bind_eq_some_iff.mp (hit r)
  have read := hit t
  dsimp only [Descriptor.read] at read
  obtain ⟨_,_,eq⟩ := Option.map_eq_some_iff.mp (hit (hit (hit read)))
  intro i _ _
  rw [← eq,← saved_eq a depth]
  rfl

theorem screen_frame (ok : DeployAdmission.check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg) (u : Work)
    (step : screen s u a = some b) (pcOK : b.pc = pc s 315) :
    Intact a.mem (a.sp-480) a.reg b.mem := by
  obtain ⟨d,desc,regs,idisk,rd,buf⟩ := opened ok l img ready pos args
  have deep := args.frame.deep
  have intact := describe_frame desc (by omega)
  have ka : (d.reg 23).toNat+32 ≤ d.sp-2576 ∨ d.sp+528 ≤ (d.reg 23).toNat := buf.keyApart
  obtain ⟨c,exe,v,next⟩ := validator_decision idisk ok regs.position buf.frame.deep regs.x19
    buf.keyFits (by omega) buf.key u.first u.second
  rw [screen,desc,Option.bind_some,exe,Option.bind_some] at step
  have branch : c.pc = pc s 297 := by
    by_cases skip : c.pc = pc s 297
    · exact skip
    rw [DeployPhysical.otherwise skip] at step
    have endpc := (congrArg GuardSave.CPU.pc (Option.some.inj step)).trans pcOK
    split at next <;> unfold pc at next endpc skip <;> omega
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
  intro i lo hi
  rw [Option.some.inj (step.symm.trans cmp),e.outside i (by omega),v.outside i (by omega)]
  exact intact i lo hi

#print axioms saved_eq
#print axioms describe_frame
#print axioms screen_frame
end
end Fastpq.Security.DeployPreserve
