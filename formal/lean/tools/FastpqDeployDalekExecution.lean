import FastpqDeployDalekTotal
import FastpqDeployDalekValidator
import FastpqDeployDalekCount
import FastpqDeployDalekPackCalls

/-! Diagnostic completion for the key from the signed transaction.
The two arithmetic rules describe the actual calls under their buffer
and limb conditions. Completion itself needs only the key width. -/
namespace Fastpq.Security.DeployDalekExecution
open DeployDalekMachine (State write)
open DeployDalekCalls (diagnostic decompressed preserved)
open DeployDalekTotal (answer status)
open DeployDalekGraph (Fn counts)
open DeployDalekSquareHelper (Bounds Read Result)
open DeployDalekPackCalls (pc frame run)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open StrictField (Limbs Loose value)
open DecoderRefinement (writeLE)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 22000
set_option maxHeartbeats 1500000

structure Helpers : Prop where
  square : ∀ f i n, (f,i,n) ∈ counts → ∀ s : State, ∀ x : Limbs,
    Bounds s → s.sp%16 = 0 → Read s.mem (s.x 0) x → Loose x →
      let t := DeployDalekCount.frame f i n s
      DeployDalekLoop.Trace (DeployDalekLoop.start t) n (DeployDalekLoop.finish t) ∧
      Result t x n (DeployDalekCount.run f i s) ∧ (DeployDalekCount.run f i s).ok = s.ok
  pack : ∀ slide i,
    (i,slide+DeployDalekWords.packEntry) ∈ GuardControl.invokes
      (slide+DeployDalekWords.ctEqEntry) DeployDalekWords.ctEq →
    ∀ s x, DeployDalekPack.Input s x →
      (run i s).ok = true ∧ preserved (frame i s) (run i s) = true ∧
      (run i s).g.size = 32 ∧ (run i s).mem = write s.mem (s.x 8) (writeLE 32 (value x)) ∧
      (run i s).x 30 = pc i+4

theorem helpers : Helpers :=
  ⟨fun _ _ _ h => DeployDalekCount.executed h,
   fun slide i h => DeployDalekPackCalls.executed i ((DeployDalekPackCalls.sites slide i).mp h)⟩

structure Execution (key : Bytes) : Prop where
  result : diagnostic key = some (answer (decompressed key))
  accepted : GuardDecision.proceeds (status key) = true ↔
    ∃ p, SignatureInput.decodePoint key = some p
  caller : ∀ scratch q m sp slide r, Layout sp slide → Loaded key m sp slide r →
    ∃ v, DeployDalekProjection.run scratch q m sp slide r = some v ∧
      Returned m sp r v (status key) ∧ WideStack.get v.mem (r 0).toNat 32 = key

theorem executed (key : Bytes) (w : key.length = 32) : Execution key :=
  ⟨DeployDalekTotal.exactResult key w,DeployDalekTotal.decision key w,
   fun scratch q _ _ _ _ l h => DeployDalekTotal.returned scratch q l w h⟩

theorem iff_width (key : Bytes) : Execution key ↔ key.length = 32 := by
  refine ⟨fun h => (DeployDalekTotal.domain key).mp ?_,executed key⟩
  rw [h.result]
  rfl

theorem success {key : Bytes} (h : Execution key)
    (decode : ∃ p, SignatureInput.decodePoint key = some p) :
    status key = 0xffffffffffffffff := by
  have ok := h.accepted.mpr decode
  unfold GuardDecision.proceeds at ok
  have eq := beq_iff_eq.mp ok
  rw [← UInt64.add_sub_cancel (status key) 1,eq]
  rfl

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  Helpers ∧ ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    Execution a.key ∧ status a.key = 0xffffffffffffffff

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨a,w,p,sig,k,b,_,_,q,got,_⟩ := h.signed
  have result := (iff_width a.key).mpr (SignatureInput.strict got).1
  exact ⟨helpers,a,w,p,sig,k,b,result,success result ⟨q,got⟩⟩

#print axioms helpers
#print axioms executed
#print axioms iff_width
#print axioms success
#print axioms verified
end Fastpq.Security.DeployDalekExecution
