import FastpqDeployConsumerEntry
import FastpqDeployConsumerIdentity

/-! Read R directly from the saved signature pointer. The overlapping
scratch stores lie below the saved-register strip. -/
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

theorem compared (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (saved : Saved m sp r a) (pos : a.pc = pc slide 18) :
    ∃ b, DeployConsumerIdentity.run slide a = some b ∧ Saved m sp r b ∧ b.reg 0 = a.reg 0 ∧
      b.pc = pc slide (if sig.take 32 = writeLE 32 1 then 574 else 34) := by
  have arg := input.kept (t:=a.mem) (fun i hi _ => saved.outside i hi)
  have stk := saved.stack
  have room := h.layout.room
  have width := input.sigWidth
  have fit := arg.signature.fits
  have sep := arg.signature.apart
  have read : get a.mem (a.reg 24).toNat 32 = sig.take 32 := by
    rw [saved.signature]
    simpa only [Nat.add_zero,List.drop_zero] using
      DeployFile.slice arg.signature.value 0 32 (by omega)
  obtain ⟨b,e,target,stack,x,regs,mem⟩ := DeployConsumerIdentity.executed pos
    (by rw [pos];exact (h.kept saved.outside).block 18 16 (by decide))
    (by omega) (by rw [saved.signature];omega) (by rw [saved.signature];omega) read
  refine ⟨b,e,⟨stack.trans stk,?_,?_,?_,?_,?_,?_,?_,?_⟩,x,target⟩
  · exact (regs _ (by decide) (by decide)).trans saved.result
  · exact (regs _ (by decide) (by decide)).trans saved.len
  · exact (regs _ (by decide) (by decide)).trans saved.message
  · exact (regs _ (by decide) (by decide)).trans saved.signature
  · exact (regs _ (by decide) (by decide)).trans saved.key
  · exact (regs _ (by decide) (by decide)).trans saved.fp
  · intro i lo hi
    exact (mem i (by omega)).trans (saved.intact i lo hi)
  · intro i hi
    exact (mem i (by omega)).trans (saved.outside i hi)

#print axioms compared
end Fastpq.Security.DeployConsumer
