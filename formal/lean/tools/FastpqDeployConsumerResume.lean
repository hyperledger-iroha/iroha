import FastpqDeployConsumerContinuity
import FastpqDeployConsumerTail

/-! Join the two sides of the final BL. Normal return is an explicit
premise. No hypothesis is made about the value returned in X0.
The adapter accepts precisely when the low byte is 255. -/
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

open AuthenticatedExecution (Evidence)
variable {c : CPU}

/-- The callee returns through X30, preserves the stack pointer and
the two live registers and does not modify the saved register strip.
The caller checks the image and its input buffers again on return. -/
structure Normal (b c : CPU) : Prop where
  address : c.pc = (b.reg 30).toNat
  stack : c.sp = b.sp
  result : c.reg 19 = b.reg 19
  payload : c.reg 26 = b.reg 26
  frame : ∀ i, b.sp+384 ≤ i → i < b.sp+480 → c.mem i = b.mem i

theorem resumed (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    {v w : Volatile} {slots : KeySchedule.Slots} {tmp : Stack} {regs : Bank}
    (entry : toVerifier m sp slide r v w slots tmp regs = some b)
    (ret : Normal b c) (img : Image disk c.mem sp slide) (live : Args k sig msg c.mem sp slide r) :
    ∃ u, complete slide c = some u ∧ Completed sp r c u ∧
      (¬ accepts u.mem r → Fields u.mem (r 8).toNat 10 (DeployDalekTotal.status k)) ∧
      Args k sig msg u.mem sp slide r ∧ Image disk u.mem sp slide := by
  have yes := passed h input entry
  obtain ⟨_,_,steps⟩ := delivered h input yes
  obtain ⟨a,eq,arrived,_⟩ := steps v w slots tmp regs
  rw [entry] at eq
  cases eq
  obtain ⟨before,payload⟩ := continuity h input yes entry
  have after : DeployConsumerFrame.Intact m (sp+1216) r c.mem := by
    intro i lo hi
    exact (ret.frame i (by rw [arrived.stack];exact lo)
      (by rw [arrived.stack];exact hi)).trans (before i lo hi)
  obtain ⟨u,e,out,rest⟩ := completed img live (ret.address.trans arrived.back)
    (ret.stack.trans arrived.stack) (ret.result.trans arrived.result) after
  refine ⟨u,e,out,?_,rest⟩
  intro no
  rw [← payload,← ret.payload]
  exact out.failure no

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : Bound raw d
  returnPath : ∀ disk m sp slide r k sig msg v w slots tmp regs b c,
    Image disk m sp slide → Args k sig msg m sp slide r →
    toVerifier m sp slide r v w slots tmp regs = some b → Normal b c →
    Image disk c.mem sp slide → Args k sig msg c.mem sp slide r →
    ∃ u, complete slide c = some u ∧ Completed sp r c u ∧
      (¬ accepts u.mem r → Fields u.mem (r 8).toNat 10 (DeployDalekTotal.status k)) ∧
      Args k sig msg u.mem sp slide r ∧ Image disk u.mem sp slide

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d :=
  ⟨bound h,fun _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ img args e ret now live =>
    resumed img args e ret now live⟩

#print axioms resumed
#print axioms verified
end Fastpq.Security.DeployConsumer
