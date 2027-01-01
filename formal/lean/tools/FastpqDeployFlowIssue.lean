import FastpqDeployCallerRun

/-! Run the caller through V111. Return the process left by the three
physical updates, the call projected at the restored link, and the two
requests still to be made by the padding routine. -/
namespace Fastpq.Security.DeployFlow
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ImportBinder (Bank)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open DeployService (Source Resident)
open DeployBind (Dispatch imports)
open PlatformExec (Job)
open PlatformCoherence (changeData)
open PlatformProcess (bytes)
open DeployCaller (Call State initializeAt store entry init_at aligned)
set_option maxRecDepth 26000
set_option maxHeartbeats 800000

def issue (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (t : State) :
    Option (Process × Call × List (Dispatch × Job)) := do
  let code ← DeployUpdate.decode s m
  let seeded ← DeploySig.save s a m
  let init ← initializeAt s a seeded t.mem
  let start := changeData seeded (store a 96 (get init 96 208))
  let u ← DeployUpdate.chain s a start reg t.x code
  let call ← DeployUpdate.bridge a u.proc u.base u.regs.x30 t
  let tail ← DeployUpdate.padding a reg
  return (u.proc,call,tail)

variable {s cache height : Nat} {a : Caller} {disk b d : Stack} {sig k msg : Bytes} {m : Process}

/-- Completing the returned requests recovers the original driver,
including every failing decode, access or update. -/
theorem issue_execute (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (t : State) :
    (issue s a m reg t).bind (fun x => DeployCaller.complete s a x.1 x.2.1 x.2.2) =
      DeployCaller.execute s a m reg t := by
  simp only [issue,DeployCaller.execute,Option.bind_eq_bind,Option.pure_def,Option.bind_assoc,
    Option.bind_some]

theorem issued (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (h : Resident a s cache b m b)
    (space : DeployPadReturn.Space a s cache) (acc : DeployPadReturn.Access a m)
    (coords : DeploySig.Key a b m)
    (rd : PlatformProcess.allow m false ((a.reg 1).toNat+32) 32 = true)
    (data : get (bytes m) ((a.reg 1).toNat+32) 32 = get b ((a.reg 1).toNat+32) 32)
    {proc : Process} (linked : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (reg : Nat → Bank) (t : State) :
    ∃ mid last d tmp, DeploySig.stage s a m = some mid ∧ Resident a s cache b mid tmp ∧
      DeployPadReturn.Access a mid ∧
      DeploySig.gate mid (sp a) (s+DeployReloc.entry+4*13) = ScalarMachine.execute proc s a sig ∧
      issue s a mid reg t = some (last,entry (sp a) s t.mem (sig.take 32) k msg,
        (imports.zip (PlatformTrace.jobs a reg)).drop 5) ∧
      DeployUpdate.Frame a s cache b last d (sig.take 32 ++ k ++ msg) := by
  have room := PlatformBorrow.regions borrow
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature]; simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded]; simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message]; simp [WideStack.get]
  have sched := DeployBind.schedule t.mem _ _ _ len key size s
  obtain ⟨mid,tmp,seeded,_,stage,first,accessMid,staged,save,stored,access,sources,scalar,same,rights⟩ :=
    DeploySig.saved img src.ok space acc h rd data
  have width : sig.length = 64 := by rw [← borrow.signature]; simp [WideStack.get]
  have branch := DeploySig.gate_eq img src.ok first accessMid (staged.trans (DeploySig.suffix borrow))
    linked valid width
  have kept := coords.kept rights (same _ coords.apart)
  obtain ⟨last,ref,d,updates⟩ := aligned src img borrow h space stored access kept sources scalar reg t sched
  refine ⟨mid,last,d,tmp,stage,first,accessMid,branch,?_,updates.frame⟩
  unfold issue
  refine DeployUpdate.bindSome (DeployUpdate.decoded img src.ok first) ?_
  refine DeployUpdate.bindSome save ?_
  refine DeployUpdate.bindSome (init_at img src.ok stored room t.mem) ?_
  refine DeployUpdate.bindSome updates.returned ?_
  refine DeployUpdate.bindSome (updates.agree.trans updates.projected) ?_
  exact DeployUpdate.bindSome (DeployUpdate.padding_eq a reg space.low) rfl

#print axioms issue_execute
#print axioms issued
end Fastpq.Security.DeployFlow
