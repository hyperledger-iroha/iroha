import FastpqDeployServiceRun
import FastpqDeployServiceSpace
import FastpqDeployServiceLoaded
import FastpqDeployBindSigned

/-! Connect the image with resolved slots to the verifier's borrowed
arguments. The process runs all seven short calls with the deployed LR
and feeds the resulting block to the challenge computation. Host cache
selection, the intermediate caller operations and the rest of the
verifier remain separate correspondence obligations. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process)
open ImportMemory (Memory)
open ImportBinder (Bank)
open ImportLoader (entry binder)
open DeployMach (fileSize endVM)
open DeployMachFix (Resolver)
open DeployConsumer (Args Image Allowed adapterRegs stageAdapter accepts toVerifier)
open DeployVerify (Work Verdict)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 32000
set_option maxHeartbeats 1600000
noncomputable section

variable {disk m : Memory} {p s cache : Nat} {sig k : Bytes} {msg : Hash}

def AtEntry (disk m : Memory) (p s cache : Nat) (k sig : Bytes) (msg : Hash) (u : Work) : Prop :=
  let sp := p+4096
  let r := adapterRegs p
  DeployHash.FromCall disk m sp s r k sig msg u ∧
  ∃ b, toVerifier m sp s r u.first u.second u.slots u.scratch u.regs = some b ∧
    ∃ (al : b.sp%16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64),
      let a := DeployVerify.caller b al deep fit
      ChallengeInputs.load a b.mem = (sig,k,msg.toList) ∧
      ∀ (reg : Nat → Bank) (prior : Process), ∃ t,
        Receipt disk b.mem a s cache sig k msg.toList reg prior t

theorem atEntry (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (gap : Space p s cache) (h : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (binder cache) (entry cache .zero) (entry cache .copy))
    (yes : Allowed k sig) (u : Work) :
    AtEntry disk m p s cache k sig msg u := by
  obtain ⟨q,point,all⟩ := DeployConsumer.delivered h args yes
  obtain ⟨b,e,pre,inputs,img⟩ := all u.first u.second u.slots u.scratch u.regs
  have ptr := DeployVerify.pointers h args e
  obtain ⟨al,deep,fit,borrow,_⟩ := DeployVerify.borrowed img inputs pre point ptr
  let a := DeployVerify.caller b al deep fit
  have atB := DeployBind.moved ok l.page l.fit ready (DeployBind.frame h args e)
  have src : Source disk b.mem a s cache :=
    ⟨ok,l,clear gap pre.stack pre.buffer ptr.1 ptr.2 al deep fit,atB⟩
  have seen := DeployBind.schedule (ChallengeStack.view a b.mem sig)
    (sig.take 32) k msg.toList (by simp [args.sigWidth]) args.keyWidth (by simp) s
  exact ⟨DeployHash.fromCall h (DeployBind.accepted ok).1 args yes u,
    b,e,al,deep,fit,ChallengeInputs.loaded borrow,receipt src img borrow seen⟩

def Signed (disk : Memory) (s cache : Nat) (initial : Memory) (fallback : Resolver)
    (k sig : Bytes) (msg : Hash) : Prop :=
  Stages disk s cache initial fallback ∧
  ∃ t, DeployVerify.load fileSize disk s initial (resolver s cache fallback) = some t ∧
    ∀ p, Space p s cache →
      let m := stageAdapter t p k sig msg.toList
      (∀ u, AtEntry disk m p s cache k sig msg u) ∧
      ∀ out, Verdict disk (p+4096) s (adapterRegs p) k sig msg out → accepts out.mem (adapterRegs p)

theorem signed (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Memory) (fallback : Resolver) (yes : SignatureInput.verifyEd k msg sig = true) :
    Signed disk s cache initial fallback k sig msg := by
  obtain ⟨t,e,ready⟩ := loaded ok l initial fallback
  obtain ⟨q,point,len,ident,_⟩ := SignatureInput.terms.mp yes
  refine ⟨stages ok l initial fallback,t,e,?_⟩
  intro p gap
  obtain ⟨h,args,next⟩ := staged ok l gap ready (SignatureInput.strict point).1 len msg
  exact ⟨atEntry ok l gap h args next ⟨⟨q,point⟩,ident⟩,fun _ out => out.accepts_iff.mpr yes⟩

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployBind.Verified raw d
  placement : ∀ s, s%16384 = 0 → s+endVM ≤ 2^64 → ∃ cache, Locations s cache
  workspace : ∀ s cache, ∃ p, Space p s cache
  refusal : Faults
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    DecoderRefinement.little (e.signature.drop 32) < SignatureInput.order ∧
    ∀ disk, DeployBind.check fileSize disk = true → ∀ s cache, Locations s cache →
      ∀ initial fallback, Signed disk s cache initial fallback e.key e.signature (SignatureRoute.message d)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  obtain ⟨e,wire,pl,sig,k,auth,pass,_⟩ := h.signed
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := h.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have yes := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at yes
  obtain ⟨_,_,_,_,bound,_⟩ := SignatureInput.terms.mp yes
  exact ⟨DeployBind.verified h,fun _ => locations,space,classified,e,wire,pl,sig,k,auth,bound,
    fun _ ok _ _ l initial fallback => signed ok l initial fallback yes⟩

#print axioms atEntry
#print axioms signed
#print axioms verified
end
end Fastpq.Security.DeployService
