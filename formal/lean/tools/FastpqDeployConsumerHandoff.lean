import FastpqDeployConsumerEntry
import FastpqDeployConsumerStart

/-! At the first instruction of the inlined key constructor, X1 still
names the same key. X0 points to the cleared output and the saved
indirect result pointer is on the stack. -/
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


structure Handoff (k sig msg : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) (b : CPU) : Prop where
  position : b.pc = pc slide 45
  stack : b.sp = sp+992
  target : b.reg 0 = (sp+1504).toUInt64
  zero : get b.mem (sp+1504) 64 = List.replicate 64 0
  key : get b.mem (b.reg 1).toNat 32 = k
  signature : get b.mem (b.reg 24).toNat 64 = sig
  message : get b.mem (b.reg 23).toNat msg.length = msg
  length : (b.reg 22).toNat = msg.length
  source : ∃ a, Saved m sp r a ∧ a.pc = pc slide 34 ∧ a.reg 0 = DeployDalekTotal.status k ∧
    DeployConsumerStart.Started slide a b

theorem handed (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (saved : Saved m sp r a) (pos : a.pc = pc slide 34) (code : a.reg 0 = DeployDalekTotal.status k) :
    ∃ b, DeployConsumerStart.run slide a = some b ∧ Handoff k sig msg m sp slide r b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  have stk := saved.stack
  have room := h.layout.room
  obtain ⟨b,e,t⟩ := DeployConsumerStart.executed pos
    (by rw [pos];exact (h.kept saved.outside).block 34 11 (by decide))
    (by rw [stk];exact saved.fp) (by omega) (by omega)
  have out : Outside sp m b.mem := by
    intro i hi
    exact (t.outside i (by omega)).trans (saved.outside i hi)
  have arg := input.kept (t:=b.mem) (fun i hi _ => out i hi)
  refine ⟨b,e,⟨t.pc_eq,?_,?_,?_,?_,?_,?_,?_,a,saved,pos,code,t⟩,arg,h.kept out⟩
  · have := t.stack;omega
  · rw [t.x0,stk]
  · have z := t.cleared
    rw [stk] at z
    exact z
  · rw [t.x1,saved.key,← input.keyWidth]
    exact arg.key.value
  · rw [t.kept 24 (by decide) (by decide) (by decide) (by decide) (by decide),
        saved.signature,← input.sigWidth]
    exact arg.signature.value
  · rw [t.kept 23 (by decide) (by decide) (by decide) (by decide) (by decide),saved.message]
    exact arg.message.value
  · rw [t.kept 22 (by decide) (by decide) (by decide) (by decide) (by decide),saved.len]
    exact input.length

#print axioms handed
end Fastpq.Security.DeployConsumer
