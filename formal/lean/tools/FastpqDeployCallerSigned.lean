import FastpqDeployMirVerify

/-! Run the fixed-width adapter with the decoded challenge caller.
Every staged key, digest and signature of the required widths yields a
verdict. For the submitted transfer the decoded payload, signature and
authority identify the inputs to the accepting run. Each verdict now
also identifies whether the adapter reaches the directly linked object. -/
namespace Fastpq.Security.DeployCaller
open DeployConsumer (accepts stageAdapter adapterRegs)
open DeployVerify (Verdict)
open DeployService (Locations Space resolver)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open WideStack (Stack)
open GuardSave (CPU)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000
noncomputable section

variable {disk : Stack} {s cache : Nat} {k sig : Bytes} {msg : Hash}

def Run (disk : Stack) (s cache : Nat) (initial : Stack) (fallback : Resolver)
    (k sig : Bytes) (msg : Hash) (extra : Nat → CPU → Prop) : Prop :=
  ∃ t, DeployVerify.load fileSize disk s initial (resolver s cache fallback) = some t ∧
    ∀ p, Space p s cache → ∀ u reg prior, ∃ out,
      executeAdapter (stageAdapter t p k sig msg.toList) p s cache u reg prior = some out ∧
      Verdict disk (p+4096) s (adapterRegs p) k sig msg out ∧
      (DeployRelink.Entered disk (stageAdapter t p k sig msg.toList) p s cache u reg prior k sig msg out ↔
        DeployConsumer.Allowed k sig) ∧
      DeployMir.AtCall disk (stageAdapter t p k sig msg.toList) p s cache u prior k sig msg out ∧
      extra p out

theorem total (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (key : k.length = 32) (width : sig.length = 64)
    (msg : Hash) :
    Run disk s cache initial fallback k sig msg (fun _ _ => True) := by
  obtain ⟨t,e,ready⟩ := DeployService.loaded ok l initial fallback
  refine ⟨t,e,?_⟩
  intro p gap u reg prior
  obtain ⟨img,args,next⟩ := DeployService.staged ok l gap ready key width msg
  have checked := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  obtain ⟨out,result,verdict⟩ := DeployVerify.executed img checked args u
  have run := (executeAdapter_eq ok l gap img args next u reg prior).trans result
  exact ⟨out,run,verdict,DeployRelink.entered_iff ok l gap img args run,
    DeployMir.atCall prior ok l gap img args next verdict,trivial⟩

theorem accepted (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (yes : SignatureInput.verifyEd k msg sig = true) :
    Run disk s cache initial fallback k sig msg (fun p out => accepts out.mem (adapterRegs p)) := by
  obtain ⟨_,point,len,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨t,e,all⟩ := total ok l initial fallback (SignatureInput.strict point).1 len msg
  refine ⟨t,e,?_⟩
  intro p gap u reg prior
  obtain ⟨out,result,v,entered,mir,_⟩ := all p gap u reg prior
  exact ⟨out,result,v,entered,mir,v.accepts_iff.mpr yes⟩

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployPost.Verified raw d
  any : ∀ disk, DeployBind.check fileSize disk = true → ∀ s cache, Locations s cache →
    ∀ initial fallback k sig, List.length k = 32 → List.length sig = 64 → ∀ msg,
      Run disk s cache initial fallback k sig msg (fun _ _ => True)
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    DeployConsumer.Allowed e.key e.signature ∧
    ∀ disk, DeployBind.check fileSize disk = true → ∀ s cache, Locations s cache →
      ∀ initial fallback,
        Run disk s cache initial fallback e.key e.signature (SignatureRoute.message d)
          (fun p out => accepts out.mem (adapterRegs p))

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,wire,pl,sig,k,auth,pass,_⟩ := h.signed
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := h.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have yes := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at yes
  obtain ⟨q,point,_,nz,_⟩ := SignatureInput.terms.mp yes
  refine ⟨DeployPost.verified h,?_,e,wire,pl,sig,k,auth,⟨⟨q,point⟩,nz⟩,
    fun _ ok _ _ l initial fallback => accepted ok l initial fallback yes⟩
  intro disk ok s cache l initial fallback key sig
  exact total ok l initial fallback

#print axioms total
#print axioms accepted
#print axioms verified
end
end Fastpq.Security.DeployCaller
