import FastpqDeployDigestCall
import FastpqDeployReduceMachine

/-! Join the two projected Graviola calls to the mapped wide
continuation. The process after the vector stores supplies the 64
bytes used by the scalar loop. Its result determines the process
on which the affine setup runs. -/
namespace Fastpq.Security.DeployChallenge
open IteratorMapping (Process)
open WideStack (Stack sp get lanes)
open ScalarMachine (Caller)
open DeployCaller (Pending)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open PlatformProcess (bytes)
open DecoderRefinement (writeLE)
open SignatureInput
open DeployNegate (state Stored)
open DeployWide (request)
set_option maxRecDepth 30000
set_option maxHeartbeats 1700000

def Through (s : Nat) (a : Caller) (pad red : Process) (t : Sha.State) : Prop :=
  ∃ out code start q,
    DeployWide.write pad (sp a+304) t = some out ∧
    ContextLink.words out (s+DeployReloc.entry+4*120) 89 = some code ∧
    DeployReduce.assemble DeployReduce.template = some (code.drop 13) ∧
    DeployWide.setup out (sp a) code = some ⟨start,sp a+304,sp a+512,8⟩ ∧
    get (bytes start) (sp a+512) 64 = lanes t ∧
    DeployWide.loop start (sp a+512) 8 code = some (WideTrace.store q) ∧
    DeployWide.store start (sp a+304) (WideTrace.store q).output = some red

variable {s height cache : Nat} {a : Caller} {b d disk : Stack} {pad red : Process}
    {pending : Pending} {sig k : Bytes} {msg : Hash} {p : Point}

theorem through (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : DeployPadReturn.Space a s cache) (acc : DeployPadReturn.Access a pad)
    (h : DeployService.Resident a s cache b pad d) {t : Sha.State}
    (run : DeployWide.reduce pad (sp a) (sp a+304) (s+DeployReloc.entry+4*120) t =
      some ⟨red,s+DeployReloc.entry+4*209,sp a+304⟩) : Through s a pad red t := by
  obtain ⟨u,wr,h1,a1,_,rd⟩ := DeployWide.written room acc h t
  have fetched := DeployWide.wide img ok h1
  obtain ⟨v,prepared,h2,a2,e2⟩ := DeployWide.setup_eq room a1 h1 rfl rd
  have input : get (bytes v) (sp a+512) 64 = lanes t := by
    rw [e2]
    exact (WideStack.ready a _ t).1
  obtain ⟨q,ran,rep⟩ := DeployWide.loop_eq a2 input
  obtain ⟨last,saved,_⟩ := DeployWide.stored room a2 h2 rep
  have actual : DeployWide.reduce pad (sp a) (sp a+304) (s+DeployReloc.entry+4*120) t =
      some ⟨last,s+DeployReloc.entry+4*120+4*(WideTrace.store q).pc,sp a+304⟩ := by
    unfold DeployWide.reduce
    refine DeployWide.bindAt wr ?_
    refine DeployWide.bindAt fetched ?_
    refine DeployWide.bindAt prepared ?_
    refine DeployWide.bindAt ran ?_
    exact DeployWide.bindAt saved rfl
  have eq : last = red := congrArg DeployWide.Result.proc (Option.some.inj (actual.symm.trans run))
  subst last
  exact ⟨u,WideLink.text,v,q,wr,fetched,DeployReduce.assembled,prepared,input,ran,saved⟩

def Reached (s : Nat) (a : Caller) (pending : Pending) (p : Point)
    (r k : Bytes) (msg : Hash) : Prop :=
  let block := Sha.pad (r ++ k ++ msg.toList)
  ∃ pad red frame value,
    DeployPadReturn.drive s a pending.mem pending.cpu (fun m _ _ _ => some m) = some pad ∧
    DeployPadReturn.compress pad s (request a s) = some (block,state block) ∧
    Through s a pad red (state block) ∧
    DeployDigest.call r k msg = some (lanes (state block)) ∧
    DeployReduce.call DeployReduce.inlineReduce (lanes (state block)) = some value ∧
    DeployWide.readScalar red (sp a+304) = some value ∧
    Stored s a red frame p ∧
    get (bytes frame) (AffineFrame.ptr a).challenge 32 = writeLE 32 value ∧
    get (bytes frame) (AffineFrame.ptr a).scalar 32 = get (bytes pending.mem) (sp a) 32 ∧
    ∀ lr, DeployGroup.calculate s a lr pending.mem pending.cpu = DeployGroup.consumeAt s a lr frame

theorem reached (hs : sig.length = 64) (hk : k.length = 32)
    (h : DeployNegate.Reached s a pending p (Sha.pad (sig.take 32 ++ k ++ msg.toList))) :
    Reached s a pending p (sig.take 32) k msg := by
  obtain ⟨u,v,w,drive,run,reduce,stored,⟨_,_,_,_,_,img,ok,room,acc,live⟩,read,challenge,
    scalar,tail⟩ := h
  have width : (sig.take 32).length = 32 := by simp [hs]
  refine ⟨u,v,w,_,drive,run,through img ok room acc live reduce,DeployDigest.reached width hk msg,
    ?_,read,stored,challenge,scalar,tail⟩
  exact DeployReduce.result _ (WideStack.width _)

#print axioms through
#print axioms reached
end Fastpq.Security.DeployChallenge
