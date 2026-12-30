import FastpqDeployUpdateAgreement

/-! Compose the instruction-level update returns with the physical
padding calls. Only the comparison proof runs the grouped projection.
The verifier consumes the frame left by the three returns. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ImportBinder (Bank)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open DeployService (Source Resident)
open DeployBind (Dispatch Schedule imports)
open PlatformExec (Job)
open PlatformCoherence (changeData)
open PlatformProcess (bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 700000
noncomputable section

variable {s cache height : Nat} {a : Caller} {disk b d : Stack} {sig k msg : Bytes} {m : Process}

structure Outcome (a : Caller) (s cache : Nat) (b m : Stack) (sig k msg : Bytes)
    (reg : Nat → Bank) (start : Process) (out : Pending) (t : State) : Prop where
  run : execute s a start reg t = some out
  live : Resident a s cache b out.mem m
  acc : DeployPadReturn.Access a out.mem
  cpu : ∃ buf, out.cpu = DeployPadReturn.atCopy (sp a) s buf
  seed : ScalarWords.load 8 (get (bytes out.mem) (sp a+304) 64) = ChallengeProgram.ivWords
  block : PlatformMapped.readBlock a out.mem = some (SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg))

private theorem trace {t : State} {reg : Nat → Bank} {out : Pending}
    {last ref : Process} {r : Bytes}
    (code : DeployUpdate.decode s m = some ⟨DeployArgs.saves,DeployArgs.blocks⟩)
    (init : initializeAt s a m t.mem = some (ContextFrame.initial t.mem))
    (updates : Aligned a s cache b m reg t r k msg last ref d)
    (low : 464 ≤ sp a)
    (done : complete s a last (entry (sp a) s t.mem r k msg)
      ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some out) :
    execute s a m reg t = some out := by
  unfold execute
  refine DeployUpdate.bindSome code ?_
  refine DeployUpdate.bindSome init ?_
  refine DeployUpdate.bindSome updates.returned ?_
  refine DeployUpdate.bindSome (updates.agree.trans updates.projected) ?_
  refine DeployUpdate.bindSome (DeployUpdate.padding_eq a reg low) ?_
  exact done

theorem executed (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m b)
    (space : DeployPadReturn.Space a s cache) (acc : DeployPadReturn.Access a m)
    (reg : Nat → Bank) (t : State) :
    ∃ out final, Outcome a s cache b final sig k msg reg m out t := by
  have room := PlatformBorrow.regions borrow
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have sched := DeployBind.schedule t.mem _ _ _ len key size s
  obtain ⟨last,ref,d,updates⟩ := aligned src img borrow h space acc reg t sched
  obtain ⟨out,tail,live,perm,cpu,seed,block⟩ := completed src img borrow updates.frame.live
    updates.frame.acc sched reg t.mem
  have init := init_at img src.ok h room t.mem
  exact ⟨out,_,trace (DeployUpdate.decoded img src.ok h) init updates space.low tail,
    live,perm,cpu,seed,block⟩

#print axioms executed
end
end Fastpq.Security.DeployCaller
