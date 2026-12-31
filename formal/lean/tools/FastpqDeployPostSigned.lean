import FastpqDeployPostRoute

/-! From the checked file and captured short routines to the adapter
verdict. Quantify over inputs of the three fixed widths before
specializing to the registered transfer and its payload digest.
The constructor, context move and verifier frame remain projections.
The group calculation uses a separate linked image. -/
namespace Fastpq.Security.DeployPost
open DeployConsumer (accepts stageAdapter adapterRegs Image)
open DeployVerify (Work Verdict caller registers memory)
open DeployService (Locations Space resolver)
open DeployMach (fileSize)
open DeployMachFix (Resolver)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open WideStack (Stack)
open GuardSave (CPU)
open IteratorMapping (Process)
open ImportBinder (Bank)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000
noncomputable section

variable {disk : Stack} {s cache : Nat} {k sig : Bytes} {msg : Hash}

def Run (disk : Stack) (s cache : Nat) (initial : Stack) (fallback : Resolver)
    (k sig : Bytes) (msg : Hash) (extra : Nat → CPU → Prop) : Prop :=
  ∃ t, DeployVerify.load fileSize disk s initial (resolver s cache fallback) = some t ∧
    ∀ p, Space p s cache → ∀ u reg prior, ∃ out,
      execute (stageAdapter t p k sig msg.toList) p s cache u reg prior = some out ∧
      Verdict disk (p+4096) s (adapterRegs p) k sig msg out ∧ extra p out

theorem total (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (key : k.length = 32) (width : sig.length = 64)
    (msg : Hash) :
    Run disk s cache initial fallback k sig msg (fun _ _ => True) := by
  obtain ⟨t,e,ready⟩ := DeployService.loaded ok l initial fallback
  refine ⟨t,e,?_⟩
  intro p gap u reg prior
  obtain ⟨img,args,next⟩ := DeployService.staged ok l gap ready key width msg
  have checked := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  obtain ⟨out,run,verdict⟩ := DeployVerify.executed img checked args u
  exact ⟨out,(execute_eq ok l gap img args next u reg prior).trans run,verdict,trivial⟩

theorem accepted (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (initial : Stack) (fallback : Resolver) (yes : SignatureInput.verifyEd k msg sig = true) :
    Run disk s cache initial fallback k sig msg (fun p out => accepts out.mem (adapterRegs p)) := by
  obtain ⟨_,point,len,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨t,e,all⟩ := total ok l initial fallback (SignatureInput.strict point).1 len msg
  refine ⟨t,e,?_⟩
  intro p gap u reg prior
  obtain ⟨out,run,v,_⟩ := all p gap u reg prior
  exact ⟨out,run,v,v.accepts_iff.mpr yes⟩

/-- The scalar rejection is independent of all library placement and
resolution conditions. It applies at verifier entry. -/
def Early : Prop :=
  ∀ {disk sp s} {b : CPU}, Image disk b.mem sp s →
    ∀ (al : b.sp % 16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64) {sig k msg},
      let a := caller b al deep fit
      ChallengeInputs.Borrow a b.mem sig k msg → ReturnFrame.SignatureSafe a →
      ¬ DecoderRefinement.little (sig.drop 32) < SignatureInput.order →
      ∀ (u : Work) (cache : Nat) (reg : Nat → Bank) (prior : Process),
        let x := ReturnFrame.returnTo a 5
        project (GroupLink.load u.other u.prior s) s b u cache reg prior =
          some ⟨x.sp,x.pc.toNat,registers x u.volatile,memory a b.mem u.temp u.link⟩

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployService.Verified raw d
  early : Early
  any : ∀ disk, DeployBind.check fileSize disk = true → ∀ s cache, Locations s cache →
    ∀ initial fallback k sig, List.length k = 32 → List.length sig = 64 → ∀ msg,
      Run disk s cache initial fallback k sig msg (fun _ _ => True)
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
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
  refine ⟨DeployService.verified h,?_,?_,e,wire,pl,sig,k,auth,
    fun _ ok _ _ l initial fallback => accepted ok l initial fallback yes⟩
  · intro disk sp s b img al deep fit sig key msg a borrow safe bad
    exact refused img al deep fit borrow safe bad
  · intro disk ok s cache l initial fallback key sig
    exact total ok l initial fallback

#print axioms total
#print axioms accepted
#print axioms verified
end
end Fastpq.Security.DeployPost
