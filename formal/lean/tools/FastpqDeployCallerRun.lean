import FastpqDeployReturnHead
import FastpqDeploySigGate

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
  key : DeploySig.Key a b out.mem
  scalar : get (bytes out.mem) (sp a) 32 = sig.drop 32
  head : get (bytes out.mem) (a.reg 1).toNat 32 = sig.take 32
  cpu : ∃ buf, out.cpu = DeployPadReturn.atCopy (sp a) s buf
  seed : ScalarWords.load 8 (get (bytes out.mem) (sp a+304) 64) = ChallengeProgram.ivWords
  block : PlatformMapped.readBlock a out.mem = some (SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg))

private theorem trace {t : State} {reg : Nat → Bank} {out : Pending}
    {last ref seeded mid : Process} {r : Bytes}
    (code : DeployUpdate.decode s mid = some ⟨DeployArgs.saves,DeployArgs.blocks⟩)
    (save : DeploySig.save s a mid = some seeded)
    (init : initializeAt s a seeded t.mem = some (ContextFrame.initial t.mem))
    (updates : Aligned a s cache b m seeded reg t r k msg last ref d)
    (low : 464 ≤ sp a)
    (done : complete s a last (entry (sp a) s t.mem r k msg)
      ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some out) :
    execute s a mid reg t = some out := by
  unfold execute
  refine DeployUpdate.bindSome code ?_
  refine DeployUpdate.bindSome save ?_
  refine DeployUpdate.bindSome init ?_
  refine DeployUpdate.bindSome updates.returned ?_
  refine DeployUpdate.bindSome (updates.agree.trans updates.projected) ?_
  refine DeployUpdate.bindSome (DeployUpdate.padding_eq a reg low) ?_
  exact done

theorem executed (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m b)
    (space : DeployPadReturn.Space a s cache) (acc : DeployPadReturn.Access a m)
    (coords : DeploySig.Key a b m)
    (rd : PlatformProcess.allow m false ((a.reg 1).toNat+32) 32 = true)
    (data : get (bytes m) ((a.reg 1).toNat+32) 32 = get b ((a.reg 1).toNat+32) 32)
    {proc : Process} (linked : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (reg : Nat → Bank) (t : State) :
    ∃ mid out final tmp, DeploySig.stage s a m = some mid ∧ Resident a s cache b mid tmp ∧
      DeployPadReturn.Access a mid ∧
      DeploySig.gate mid (sp a) (s+DeployReloc.entry+4*13) = ScalarMachine.execute proc s a sig ∧
      Outcome a s cache b final sig k msg reg mid out t := by
  have room := PlatformBorrow.regions borrow
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have sched := DeployBind.schedule t.mem _ _ _ len key size s
  obtain ⟨mid,_,seeded,_,stage,first,accessMid,tmp,save,stored,access,sources,scalar,same,rights⟩ :=
    DeploySig.saved img src.ok space acc h rd data
  have width : sig.length = 64 := by rw [← borrow.signature]; simp [WideStack.get]
  have branch := DeploySig.gate_eq img src.ok first accessMid (tmp.trans (DeploySig.suffix borrow))
    linked valid width
  have kept := coords.kept rights (same _ coords.apart)
  obtain ⟨last,ref,d,updates⟩ := aligned src img borrow h space stored access kept sources scalar reg t sched
  obtain ⟨out,tail,live,perm,cpu,seed,block,calls⟩ := completed src img borrow updates.frame.live
    updates.frame.acc sched reg t.mem
  have init := init_at img src.ok stored room t.mem
  have done := DeploySig.finished src borrow sched reg updates.frame _ live calls
  exact ⟨mid,out,_,_,stage,first,accessMid,branch,trace (DeployUpdate.decoded img src.ok first) save init updates space.low tail,
    live,perm,done.1,done.2,DeployReturn.signatureHead borrow updates.frame live,cpu,seed,block⟩

#print axioms executed
end
end Fastpq.Security.DeployCaller
