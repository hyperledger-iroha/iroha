import FastpqDeployNegateMachine

/-! The verifier uses the projected Rust calls at bb2 and bb6.
On the canonical-scalar path the group frame holds the two slices
returned by the second call. -/
namespace Fastpq.Security.DeployNegate
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open DeployConsumer (Image Args AtVerifier adapterRegs toVerifier)
open DeployReloc (entry)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployService (Resident Locations Space)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point order decodePoint)
open DecoderRefinement (little)
open GuardSave (CPU)
set_option maxRecDepth 30000
set_option maxHeartbeats 1600000
def services : DeployMir.Library := {DeployScalar.services with negate := call inlineNeg}

theorem evaluated {v : DeployMir.Slice} {m : Stack} (h : DeployMir.Halves m v)
    {k : Bytes} (msg : Hash) {q : Point} (point : decodePoint k = some q) :
    DeployMir.Machine.evaluate services m ⟨v,k,msg,q⟩ =
      some (.ok (DeployMir.verdict (v.bytes m) k msg q)) := by
  rw [← DeployScalar.evaluated h k msg q,DeployMir.Machine.refines,DeployMir.Machine.refines]
  change some (DeployMir.verify services m v k msg q) =
    some (DeployMir.verify DeployScalar.services m v k msg q)
  have same : services.negate q = DeployScalar.services.negate q :=
    call_eq point inlineNeg (result point)
  rw [DeployMir.borrow h,DeployMir.borrow h]
  simp only [DeployMir.process,same]
  rfl

noncomputable section
def AtEntry (s cache : Nat) (t : CPU) (prior : Process) (k sig : Bytes) (msg : Hash)
    (q : Point) : Prop :=
  (∀ size lib, DeployObject.certify size lib = true →
    ∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      assemble template = some ((ws.drop 214).take 19)) ∧
  ∃ al deep fit mid,
    let a := DeployVerify.caller t al deep fit
    let m := DeployRelink.mapped s cache t al deep fit prior
    DeploySig.stage s a m = some mid ∧
    (little (sig.drop 32) < order →
      DeploySig.gate mid (sp a) (s+DeployReloc.entry+4*13) = some (52,1,0,4) ∧
      ∀ reg, ∃ pending,
        DeployCaller.execute s a mid reg (DeployCaller.scratch a t.mem sig reg) = some pending ∧
        Reached s a pending q (SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg.toList)))

theorem atEntry {disk m : Stack} {p s cache : Nat} {k sig : Bytes} {msg : Hash}
    {u : DeployVerify.Work} {q : Point} {t : CPU}
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (point : decodePoint k = some q)
    (go : toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t)
    (entry : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t) (prior : Process) :
    AtEntry s cache t prior k sig msg q := by
  obtain ⟨al,deep,fit,mid,_,stage,gate,_⟩ := DeployScalar.atEntry ok l gap img args point go entry prior
  refine ⟨fun _ _ h => archived h,al,deep,fit,mid,stage,?_⟩
  intro small
  constructor
  · rw [← gate.gate,gate.completed,decide_eq_true small]
    rfl
  intro reg
  obtain ⟨_,_,calls⟩ := DeployConsumer.delivered img args (DeployConsumer.passed img args go)
  obtain ⟨t',other,_,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
  have same := Option.some.inj (other.symm.trans go)
  subst t'
  have ptr := DeployVerify.pointers img args go
  obtain ⟨_,_,_,borrow,coords,_⟩ := DeployVerify.borrowed here inputs entry point ptr
  let a := DeployVerify.caller t al deep fit
  have clear := DeployService.clear gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  have resident := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  have room : DeployPadReturn.Space a s cache := DeployPadReturn.space gap entry.stack
  have space := DeploySig.space gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  obtain ⟨rd,data,keyRead,keyBytes⟩ := DeploySig.mapped space t.mem prior
  have access := DeployPadReturn.access room t.mem (DeploySig.extra a t.mem prior)
  have moved := DeployBind.moved ok l.page l.fit ready (DeployBind.frame img args go)
  have src : DeployService.Source disk t.mem a s cache := ⟨ok,l,clear,moved⟩
  have valid : ScalarLink.Valid s := by
    have bound : s+0x118d08000 ≤ 2^64 := here.layout.fits
    refine ⟨here.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  obtain ⟨mid',pending,_,_,started,_,_,_,h⟩ := DeployCaller.executed src here borrow resident room
    access (space.coordinates keyRead keyBytes) rd data (GroupLink.mapped u.other u.prior valid)
    valid reg (DeployCaller.scratch a t.mem sig reg)
  have eq := Option.some.inj (started.symm.trans stage)
  subst mid'
  exact ⟨pending,h.run,reached here ok room h point coords⟩

#print axioms evaluated
#print axioms atEntry
end
end Fastpq.Security.DeployNegate
