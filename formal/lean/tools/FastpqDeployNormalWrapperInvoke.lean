import FastpqDeployNormalWrapperStore

/-! Run from dispatcher entry to the LR supplied by the wrapper.
The saved strip above the result slot survives this whole execution. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployAdmission
open DeployPreserve (release released)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (writeLE)
open IteratorMapping (Process)
open DeployVerify (Work)
set_option maxHeartbeats 1200000
set_option maxRecDepth 28000

def invoke (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (b : CPU) : Option CPU := do
  let x ← screen s u b
  let y ← side s cache u reg prior x
  release s y

/-- For the original caller this is the same dispatcher following its BL. -/
theorem agreement (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) :
    (call s a).bind (invoke s cache u reg prior) = ReturnPath.dispatch s cache u reg prior a := by
  unfold invoke ReturnPath.dispatch
  apply congrArg (Option.bind (call s a))
  funext b
  apply congrArg (Option.bind (screen s u b))
  funext x
  by_cases yes : x.pc = pc s 315 <;>
    simp only [side,prepare,yes,↓reduceIte,Option.bind_eq_bind,Option.bind_assoc]

noncomputable section
structure Returned (disk : Stack) (s : Nat) (b fin : CPU) (code : Nat) : Prop where
  image : Image disk fin.mem (b.sp-528-1216) s
  position : fin.pc = (b.reg 30).toNat
  stack : fin.sp = b.sp
  regs : ∀ i, 19 ≤ i → i ≤ 30 → fin.reg i = b.reg i
  tag : get fin.mem b.sp 8 = writeLE 8 code
  kept : ∀ i, b.sp+32 ≤ i → fin.mem i = b.mem i

variable {disk : Stack} {s cache : Nat} {b : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash}

theorem invoked (ok : check disk = true) (l : Locations s cache)
    (img : Image disk b.mem (b.sp-528-1216) s) (ready : Ready disk b.mem s cache)
    (pos : b.pc = pc s 0) (args : Incoming s cache b kp sigp k sig msg)
    (ptr : (b.reg 8).toNat = b.sp) (room : Output s (b.reg 8))
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ fin, invoke s cache u reg prior b = some fin ∧ Returned disk s b fin (ReturnPath.tag k sig msg) := by
  obtain ⟨x,step,r⟩ := screened (base ok) l img ready pos args u
  obtain ⟨frame,x8⟩ := ReturnPath.Early.frame (base ok) l img ready pos args u step
  have high := higher (base ok) l img ready pos args u step
  obtain ⟨y,go,w⟩ := stored ok l r ptr room x8 u reg prior
  have deep := args.frame.deep
  have sp := r.stack
  have intact : DeployConsumerFrame.Intact b.mem (b.sp-480) b.reg y.mem := by
    intro i lo hi
    exact (w.mem i (by omega) (by omega)).trans (frame i lo hi)
  obtain ⟨fin,done,ret⟩ := released w.image (base ok) w.pos (by rw [w.stack]; omega) intact
  refine ⟨fin,DeployWide.bindAt step (DeployWide.bindAt go done),?_,ret.position,ret.stack,
    ret.registers,?_,?_⟩
  · rw [ret.memory,← sp]; exact w.image
  · rw [ret.memory]; exact w.tag
  · intro i hi
    rw [ret.memory,w.mem i (by omega) (Or.inr hi),high i (by omega)]

#print axioms agreement
#print axioms invoked
end
end Fastpq.Security.DeployFlow.Normal
