import FastpqDeployConsumerRoute
import FastpqDeployConsumerWitness

/-! Join the caller to the submitted wire bytes. The constructor is
reachable exactly when the public point decodes and R is not the
encoded identity. This boundary precedes the signature equation. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open AuthenticatedExecution (Evidence)
open DeployDalekTotal (status)
open DeployMach (fileSize endVM)

def Allowed (k sig : Bytes) : Prop :=
  (∃ q, SignatureInput.decodePoint k = some q) ∧ sig.take 32 ≠ writeLE 32 1

theorem gate (width : k.length = 32) (o : Outcome k sig msg m sp slide r b) :
    Handoff k sig msg m sp slide r b ↔ Allowed k sig := by
  rw [Allowed,← DeployDalekTotal.decision k width]
  unfold Outcome at o
  split at o
  · rename_i pass
    split at o
    · rename_i eq
      exact ⟨fun t => by have := t.stack;have := o.stack;omega,fun p => (p.2 eq).elim⟩
    · rename_i ne
      exact ⟨fun _ => ⟨pass,ne⟩,fun _ => o⟩
  · rename_i no
    exact ⟨fun t => by have := t.stack;have := o.stack;omega,fun p => (no p.1).elim⟩

def Decision (k sig msg : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) : Prop :=
  ∀ v w : Volatile, ∃ b, run m sp slide r v w = some b ∧ Outcome k sig msg m sp slide r b ∧
    Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide ∧
    (Handoff k sig msg m sp slide r b ↔ Allowed k sig)

theorem decision (h : Image disk m sp slide) (args : Args k sig msg m sp slide r) :
    Decision k sig msg disk m sp slide r := by
  intro v w
  obtain ⟨b,e,o,a,t⟩ := executed h args v w
  exact ⟨b,e,o,a,t,gate args.keyWidth o⟩

def Transfer (k sig msg : Bytes) : Prop :=
  ∀ disk, check fileSize disk = true → ∀ slide, slide % 16384 = 0 → slide+endVM ≤ 2^64 →
    (∃ m sp r, Image disk m sp slide ∧ Args k sig msg m sp slide r) ∧
    ∀ m sp r, Image disk m sp slide → Args k sig msg m sp slide r →
      ∀ v w, ∃ b, run m sp slide r v w = some b ∧ Handoff k sig msg m sp slide r b

theorem transfer (key : k.length = 32) (signature : sig.length = 64) (message : msg.length = 32)
    (good : Allowed k sig) : Transfer k sig msg := by
  intro disk ok slide page fits
  refine ⟨prepared ok page fits key signature message,?_⟩
  intro m sp r h a v w
  obtain ⟨b,e,_,_,_,iff⟩ := decision h a v w
  exact ⟨b,e,iff.mpr good⟩

structure Session (raw : Bytes) (d : Evidence) : Prop where
  control : DeployPhysicalLinked.Session raw d
  inhabited : ∀ other, ∃ disk, check fileSize disk = true ∧ disk = DeployFile.overlay other observations
  arbitrary : ∀ disk m sp slide r k sig msg, Image disk m sp slide → Args k sig msg m sp slide r →
    Decision k sig msg disk m sp slide r
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    Transfer e.key e.signature (SignatureRoute.message d).toList

theorem session {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Session raw d := by
  obtain ⟨e,wire,p,sig,k,auth,pass,_,q,got,_⟩ := h.signed
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := h.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have valid := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at valid
  obtain ⟨_,_,width,nz,_⟩ := SignatureInput.terms.mp valid
  exact ⟨DeployPhysicalLinked.session h,concrete,fun _ _ _ _ _ _ _ _ => decision,
    e,wire,p,sig,k,auth,transfer (SignatureInput.strict got).1 width (by simp) ⟨⟨q,got⟩,nz⟩⟩

#print axioms gate
#print axioms decision
#print axioms transfer
#print axioms session
end Fastpq.Security.DeployConsumer
