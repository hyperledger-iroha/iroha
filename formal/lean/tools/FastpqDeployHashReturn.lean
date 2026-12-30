import FastpqDeployHashCompute
import FastpqDeployHashOperands
import FastpqDeployHashWitness
import FastpqDeployVerifySigned

/-! Execute the verifier return with the challenge computed from the
daemon image. The comparison uses the actual registers, stack and
return address passed by the adapter. -/
namespace Fastpq.Security.DeployHash
open DeployConsumer (Image Args Allowed accepts complete toVerifier)
open DeployVerify (Work Verdict caller registers memory)
open DeployMach (fileSize endVM)
open IteratorMapping (Process)
open WideStack (Stack)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

variable {disk m : Stack} {sp slide : Nat} {r : Bank} {k sig : Bytes} {msg : Hash}

def project (proc : Process) (slide : Nat) (b : CPU) (u : Work) : Option CPU :=
  if al : b.sp % 16 = 0 then
    if deep : 2560 ≤ b.sp then
      if fit : b.sp < 2^64 then
        let c := caller b al deep fit
        (ReturnMachine.execute proc slide c b.mem u.temp u.link
          (ReturnFrame.readBack c b.mem u.temp u.link)
          (fun _ => compute proc slide c b.mem)).map fun x =>
          ⟨x.sp,x.pc.toNat,registers x u.volatile,memory c b.mem u.temp u.link⟩
      else none
    else none
  else none

theorem project_eq {b : CPU} (h : Image disk b.mem sp slide) (ok : check fileSize disk = true)
    {proc : Process} (linked : GroupLink.Mapped proc slide) (v : ScalarLink.Valid slide) (u : Work) :
    project proc slide b u = DeployVerify.project proc slide b u.temp u.link u.volatile := by
  simp only [project,DeployVerify.project,compute_eq h ok linked v]

def FromCall (disk m : Stack) (sp slide : Nat) (r : Bank) (k sig : Bytes)
    (msg : Hash) (u : Work) : Prop :=
  let proc := GroupLink.load u.other u.prior slide
  ∃ b t out, toVerifier m sp slide r u.first u.second u.slots u.scratch u.regs = some b ∧
    DeployVerify.connect proc slide b = true ∧
    project proc slide b u = some t ∧ DeployVerify.Returned disk sp slide r k sig msg b t ∧
    complete slide t = some out ∧ Verdict disk sp slide r k sig msg out

theorem fromCall (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (args : Args k sig msg.toList m sp slide r) (yes : Allowed k sig) (u : Work) :
    FromCall disk m sp slide r k sig msg u := by
  obtain ⟨q,point,calls⟩ := DeployConsumer.delivered h args yes
  obtain ⟨b,e,atCall,inputs,img⟩ := calls u.first u.second u.slots u.scratch u.regs
  obtain ⟨mapped,link⟩ := DeployVerify.connected img (recovered img ok).1 atCall.address u.other u.prior
  obtain ⟨c,step,post⟩ := DeployVerify.returned mapped link.valid img inputs atCall point
    (DeployVerify.pointers h args e) yes.2 u.temp u.link u.volatile
  obtain ⟨out,last,done,bad,kept,final⟩ := DeployConsumer.resumed h args e post.normal post.image post.args
  have pass := (DeployDalekTotal.decision k args.keyWidth).mpr yes.1
  refine ⟨b,c,out,e,link.checked,(project_eq img ok mapped link.valid u).trans step,post,last,
    done.stack,done.link,done.registers,final,kept,done.accepted.trans post.verdict,?_⟩
  rw [DeployStrictExit.selected pass]; exact bad

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployVerify.Verified raw d
  existsFile : ∀ other, check fileSize (DeployFile.overlay other observations) = true
  fields : ∀ slide, slide % 16384 = 0 → Operands slide
  branches : ∀ slide, GuardControl.invokes (slide+DeployReloc.entry) DeployReloc.body =
      atSlide slide verifySites ∧
    GuardControl.invokes (slide+DeployReloc.updateEntry) DeployReloc.update = atSlide slide updateSites ∧
    GuardControl.invokes (slide+padEntry) pad = atSlide slide padSites ∧
    GuardControl.invokes (slide+compressEntry) compress = []
  any : ∀ disk m sp slide r k sig (msg : Hash), Image disk m sp slide → check fileSize disk = true →
    Args k sig msg.toList m sp slide r → Allowed k sig → ∀ u, FromCall disk m sp slide r k sig msg u
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.signature = e.signature ∧
    d.tx.payloadBytes = e.payload ∧ d.tx.witness = .ed25519 e.key ∧
    ∀ disk m sp slide r, Image disk m sp slide → check fileSize disk = true →
      Args e.key e.signature (SignatureRoute.message d).toList m sp slide r →
      ∀ u, FromCall disk m sp slide r e.key e.signature (SignatureRoute.message d) u ∧
        ∀ out, Verdict disk sp slide r e.key e.signature (SignatureRoute.message d) out → accepts out.mem r

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  have prior := DeployVerify.verified h
  obtain ⟨e,wire,pl,sig,k,_,signed⟩ := prior.submitted
  refine ⟨prior,concrete,fun _ page => operands page,calls,fun _ _ _ _ _ _ _ _ => fromCall,
    e,wire,sig,pl,k,?_⟩
  intro disk m sp slide r img ok args u
  obtain ⟨_,run⟩ := signed disk (recovered img ok).1 slide img.layout.page img.layout.fits
  obtain ⟨_,_,v,yes⟩ := run m sp r img args u
  have good := v.accepts_iff.mp yes
  obtain ⟨p,point,_,identity,_⟩ := SignatureInput.terms.mp good
  exact ⟨fromCall img ok args ⟨⟨p,point⟩,identity⟩ u,fun _ x => x.accepts_iff.mpr good⟩

#print axioms project_eq
#print axioms fromCall
#print axioms verified
end Fastpq.Security.DeployHash
