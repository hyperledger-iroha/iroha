import FastpqBundleVerify
import FastpqStrictSource
import FastpqManifestIdentity

/-! Read a payment from its signed wire and the proof and limits from
the compiled bundle call. The public relation, statement and state are
typed inputs. Missing call data and an exhausted iterator cannot produce
a successful payment. -/
namespace Fastpq.Security.BundleAdmission
open FieldRealization FixedAirInputs
open PaymentInput (Context)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
open Link.NativeLoading (placement)
open Native.Abi (Relation)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
  (r : Relation) (slide : UInt64) (x : BundleCall.Input UInt64) (m : ReturnBytes.Memory)
  (c : Context) (signed : Bytes)

def admit : Option Evidence := do
  let d ← StrictSource.admit (ManifestEvidence.install c) signed a.source
  guard (BundleVerify.verify v p h a log raw f r slide x m = some true)
  return d

def submission (bs : Bytes) (l : Codegen.Segment) :=
  Codegen.submitted {a with bytes := bs} l

theorem exact_gate (hs : placement slide) (d : Evidence) :
    admit v p h a log raw f r slide x m c signed = some d ↔
    PaymentInput.admit (ManifestEvidence.install c) signed a.source = some d ∧
    ∃ bs l receipt, BundleVerify.enter r slide x m = some (bs,l) ∧
      Implementation.decision v p h (submission a bs l) log = some receipt := by
  have gate : BundleVerify.verify v p h a log raw f r slide x m = some true ↔
      ∃ bs l receipt, BundleVerify.enter r slide x m = some (bs,l) ∧
        Implementation.decision v p h (submission a bs l) log = some receipt := by
    unfold BundleVerify.verify
    cases BundleVerify.enter r slide x m with
    | none => simp
    | some pair =>
      obtain ⟨bs,l⟩ := pair
      simp only [bind,Option.bind_some,BundleMachine.decision v p h _ log l raw f r slide hs]
      simp [submission,Option.isSome_iff_exists]
      constructor
      · exact fun ok => ⟨bs,l,⟨rfl,rfl⟩,ok⟩
      · rintro ⟨_,_,⟨rfl,rfl⟩,ok⟩; exact ok
  rw [← gate,admit,StrictSource.admit_eq]
  by_cases good : BundleVerify.verify v p h a log raw f r slide x m = some true
  · simp [guard,good]
  · simp [guard,good,Option.bind_eq_some_iff]

theorem from_bytes (hs : placement slide) {bs l} (sup : BundleVerify.Supplied x m bs l)
    (d : Evidence) :
    admit v p h a log raw f r slide x m c signed = some d ↔
      PaymentInput.admit (ManifestEvidence.install c) signed a.source = some d ∧
      (Implementation.decision v p h (submission a bs l) log).isSome = true := by
  rw [exact_gate v p h a log raw f r slide x m c signed hs]
  simp [BundleVerify.read r slide hs sup,Option.isSome_iff_exists]
  intro _
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,ok⟩; exact ok
  · exact fun ok => ⟨bs,l,⟨rfl,rfl⟩,ok⟩

theorem authorized (hs : placement slide) {d}
    (ok : admit v p h a log raw f r slide x m c signed = some d) :
    ManifestEvidence.Bound c signed d ∧ PaymentInput.Authenticated c signed d ∧
    TransferPolicy.Allowed c.request.world c.request.actor c.request.source ∧
    EffectExecution.applyEntry c.request.before c.request.entry =
      some (TransferAdmission.afterState c.request) ∧
    BlockReader.admitted c.origin c.text signed d c.request a.source := by
  have input := ((exact_gate v p h a log raw f r slide x m c signed hs d).mp ok).1
  have gate := ((PaymentInput.exact_gate ..).mp input).2
  obtain ⟨policy,_,writes⟩ := (TransferAdmission.gate_iff ..).mp
    ((Bool.and_eq_true ..).mp gate.2.2.1.1.2).2
  have auth := PaymentInput.authenticated input
  exact ⟨ManifestEvidence.bound input,auth,policy,writes,gate⟩

theorem witness (hs : placement slide) {d cols} (sheet : ConcreteAir.Sheet)
    (ok : admit v p h a log raw f r slide x m c signed = some d)
    (w : LedgerRows.Witness v h.code sheet a.source.fixed.statement cols) :
    ManifestEvidence.Bound c signed d ∧
    BlockReader.Corresponds c.origin c.text signed d c.request v h.code sheet a.source cols := by
  obtain ⟨binding,_,_,_,gate⟩ := authorized v p h a log raw f r slide x m c signed hs ok
  exact ⟨binding,BlockReader.every_witness.mp ⟨gate,w⟩⟩

end
end Fastpq.Security.BundleAdmission
