import FastpqDeployConsumerBound

/-! The 96 saved bytes from the entry remain available at the
signature call. This proof tracks the strip separately from the
arithmetic result and the three borrowed arguments. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open DeployConsumerFrame (Intact)
open SignatureInput (Point)
variable {c d : CPU} {q : Point}

theorem strip (h : Image disk a.mem sp slide) (out : Handoff k sig msg m sp slide r a)
    {slots : KeySchedule.Slots} {tmp : Stack} {regs : Bank}
    (e : constructor slide a slots tmp regs = some c) :
    Intact m (sp+1216) r c.mem := by
  obtain ⟨s,saved,_,_,beg⟩ := out.source
  have stack := saved.stack
  have start := out.stack
  have target : (a.reg 19).toNat = sp+1504 := by
    rw [beg.x19,stack]
    exact GuardPowerBytes.repr (by have := h.layout.room;omega)
  unfold constructor at e
  obtain ⟨x,_,eq⟩ := Option.map_eq_some_iff.mp e
  subst c
  intro i lo hi
  have use : a.mem i = s.mem i := beg.outside i (by omega)
  change put (ReturnSave.scratch a.mem tmp a.sp (a.sp+192)) (a.reg 19).toNat
    (writeLE 32 x.2.1 ++ writeLE 32 x.2.2) i = _
  rw [WideStack.outside _ _ _ _ (by
    rw [List.length_append,CompactFields.width,CompactFields.width,target];omega),
    ReturnSave.scratch,otherwise (show ¬(a.sp ≤ i ∧ i < a.sp+192) by omega),use]
  exact saved.intact i lo hi

theorem popped (h : Image disk a.mem sp slide) (out : Handoff k sig msg m sp slide r a)
    (post : Epilogue a c sp slide q) (pop : DeployConsumerPop.run slide c = some d) :
    d.mem = c.mem ∧ d.reg 26 = DeployDalekTotal.status k := by
  obtain ⟨s,saved,_,status,beg⟩ := out.source
  have stk := saved.stack
  obtain ⟨u,exec,_,_,mem,_,_,_,_,keep⟩ := DeployConsumerPop.executed
    (base:=sp+1216) (r:=s.reg) (h.kept post.outside) post.position
    (by rw [post.stack];omega) (by omega)
    (by rw [post.saves _ (by omega) (by omega),← stk];exact beg.low)
    (by rw [post.saves _ (by omega) (by omega),← stk];exact beg.high)
  rw [pop] at exec
  cases exec
  exact ⟨mem,(keep 26 (by decide) (by decide) (by decide) (by decide)).trans
    ((post.regs 26 (by decide) (by decide)).trans (beg.x26.trans status))⟩

theorem packedStrip (h : Image disk a.mem sp slide) (input : Args k sig msg a.mem sp slide r)
    (pre : ForCopy sp slide r q a) (intact : Intact m (sp+1216) r a.mem)
    (call : dispatch slide a = some b) :
    Intact m (sp+1216) r b.mem ∧ b.reg 26 = a.reg 26 := by
  have stk := pre.stack
  have room := h.layout.room
  have len := input.keyWidth
  have cap := input.key.fits
  have sep := input.key.apart
  obtain ⟨t,run,_,out⟩ := DeployConsumerPack.executed (ptr:=(a.reg 25).toNat)
    (h.block 534 29 (by decide)) (by omega) (by rw [pre.key];omega)
    (by rw [pre.key];omega) pre.point (key:=k) (by rw [pre.key,← len];exact input.key.value)
  have same : Outside sp a.mem t := fun i hi => out i (by omega)
  let u : CPU := {a with mem := t,pc := a.pc+4*29}
  have pos : u.pc = pc slide 563 := by change a.pc+4*29 = _;rw [pre.pc_eq];rfl
  rw [dispatch,selected (show a.pc = pc slide 534 ∧ (a.reg 27).toNat = a.sp+112 from
      ⟨pre.pc_eq,pre.target⟩),run,Option.bind_some] at call
  change send slide u = some b at call
  rw [sent (a:=u) (h.kept same) pos] at call
  cases call
  exact ⟨fun i lo hi => (out i (by omega)).trans (intact i lo hi),rfl⟩

#print axioms strip
#print axioms popped
#print axioms packedStrip
end Fastpq.Security.DeployConsumer
