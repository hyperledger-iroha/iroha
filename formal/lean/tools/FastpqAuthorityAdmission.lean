import FastpqAuthorityRouted
import FastpqAuthorityRouteFresh

/-! Keep all branches at the dispatch entry. The only extension through
the writer and verifier is for the transaction-owned route. Construct
one direct input with an absent prepared pointer as well. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open SignedWire (Envelope)
open DeployService (Locations)
open DeployFlow.Normal
set_option maxHeartbeats 980000
set_option maxRecDepth 20000
noncomputable section

def Admission (raw : Bytes) (d : Evidence) (e : Envelope) (fields : PayloadWire.Fields) : Prop :=
  Linked raw d e fields ∧
  ∀ disk, Checked disk → Step.check disk = true → ∀ s cache, Locations s cache →
    (∀ f a sp, Route.Input disk s cache f a sp d.tx.signature →
      Selected raw e fields disk s cache f a sp) ∧
    ∀ (initial : Stack) (other : DeployMachFix.Resolver), ∃ (m : Stack) (f : Nat) (a : CPU) (sp : UInt64),
      DeployVerify.load DeployMach.fileSize disk s initial
        (DeployService.resolver s cache (Slot.fallback disk s cache other)) = some m ∧
      (∀ i, f ≤ i → i < f+1056 → a.mem i = m i) ∧
      Route.Input disk s cache f a sp d.tx.signature ∧ Step.verify a ∧ Step.direct a ∧
      DeployFlow.Digest.load a.mem ((a.reg 1).toNat+64) = 0 ∧
      Step.single a.mem (a.reg 1).toNat = true ∧
      Selected raw e fields disk s cache f a sp

theorem admission {raw : Bytes} {d : Evidence} {e : Envelope} {fields : PayloadWire.Fields}
    (decoded : SignedWire.decode raw = some e) (prior : PayloadNative.Linked raw d e fields) :
    Admission raw d e fields := by
  have h := linked decoded prior
  refine ⟨h,?_⟩
  intro disk ok code s cache loc
  refine ⟨fun _ _ _ => selected h ok code loc,?_⟩
  intro initial other
  have len : d.tx.signature.length = 64 := by
    rw [prior.1.sig]
    exact (DeployWire.layout decoded).valid.1
  obtain ⟨m,f,a,sp,load,empty,x,verify,normal,bare,single⟩ := Route.fresh ok.bind loc initial other len
  exact ⟨m,f,a,sp,load,empty,x,verify,normal,bare,single,selected h ok code loc x⟩

#print axioms admission
end
end Fastpq.Security.AuthorityNative
