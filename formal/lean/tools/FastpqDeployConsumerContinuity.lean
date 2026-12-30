import FastpqDeployConsumerPreserve

/-! Track the save area at the original indirect call. The statement
applies to every projected arrival, independently of the constructor's
initial slots, scratch bytes and volatile register values. -/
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

theorem continuity (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (yes : Allowed k sig) {v w : Volatile} {slots : KeySchedule.Slots} {tmp : Stack} {regs : Bank}
    (reached : toVerifier m sp slide r v w slots tmp regs = some b) :
    Intact m (sp+1216) r b.mem ∧ b.reg 26 = DeployDalekTotal.status k := by
  obtain ⟨u,q,runEq,out,args,img,point,_⟩ := coordinates h input yes v w
  obtain ⟨c,construct,post⟩ := exposed img out point slots tmp regs
  obtain ⟨d,pop,pre,argD,imgD⟩ := restored img args out post
  simp only [toVerifier,runEq,bind,Option.bind_some,out.position,out.stack,and_self,↓reduceIte,
    construct,pop] at reached
  have early := strip img out construct
  obtain ⟨mem,reg⟩ := popped img out post pop
  have mid : Intact m (sp+1216) r d.mem := by rw [mem];exact early
  obtain ⟨saved,last⟩ := packedStrip imgD argD pre mid reached
  exact ⟨saved,last.trans reg⟩

theorem passed {v w : Volatile} {slots : KeySchedule.Slots} {tmp : Stack} {regs : Bank}
    (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (reached : toVerifier m sp slide r v w slots tmp regs = some b) :
    Allowed k sig := by
  obtain ⟨a,e,o,_,_,iff⟩ := decision h input v w
  apply iff.mp
  have stk : a.sp = sp+992 := by
    apply Classical.byContradiction
    intro ne
    simp only [toVerifier,e,bind,Option.bind_some,ne,and_false,↓reduceIte] at reached
    cases reached
  unfold Outcome at o
  split at o
  · split at o
    · have := o.stack;omega
    · exact o
  · have := o.stack;omega

#print axioms continuity
#print axioms passed
end Fastpq.Security.DeployConsumer
