import FastpqDeployDalekShared

/-! Bind the shared diagnostic workspace to the signed key and the
validator's projected return. The caller supplies its layout, and the
initial contents of the private workspace may be arbitrary. -/
namespace Fastpq.Security.DeployDalekWorkspace
open DeployDalekMachine (Mem)
open DeployDalekShared (diagnostic)
open DeployDalekTotal (status)
open DeployDalekExecution (Execution)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 1400000

def Response (k : Bytes) (data : Mem) (code : UInt64) :=
  ∃ ab, diagnostic data k = some ab ∧ GuardDecision.result k ab.1 ab.2 = code

theorem response {k : Bytes} (run : Execution k) (data : Mem) (size : data.size = 2560) :
    Response k data (status k) := by
  refine ⟨DeployDalekTotal.answer (DeployDalekCalls.decompressed k),?_,rfl⟩
  rw [DeployDalekShared.agrees data size,run.result]

theorem decision (k : Bytes) (w : k.length = 32) (data : Mem) (size : data.size = 2560) :
    ∃ ab, diagnostic data k = some ab ∧
      (GuardDecision.proceeds (GuardDecision.result k ab.1 ab.2) = true ↔
        ∃ p, SignatureInput.decodePoint k = some p) := by
  have r := DeployDalekExecution.executed k w
  obtain ⟨ab,h,eq⟩ := response r data size
  exact ⟨ab,h,eq.symm ▸ r.accepted⟩

structure Accepted (k : Bytes) : Prop where
  allData : ∀ data : Mem, data.size = 2560 → Response k data 0xffffffffffffffff
  caller : ∀ scratch q m sp slide r, Layout sp slide → Loaded k m sp slide r →
    ∃ v, DeployDalekProjection.run scratch q m sp slide r = some v ∧
      Returned m sp r v 0xffffffffffffffff ∧ WideStack.get v.mem (r 0).toNat 32 = k

theorem accepted {k : Bytes} (run : Execution k) (success : status k = 0xffffffffffffffff) :
    Accepted k := by
  constructor
  · intro data size
    rw [← success]
    exact response run data size
  · intro scratch q m sp slide r l h
    rw [← success]
    exact run.caller scratch q m sp slide r l h

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  DeployDalekExecution.Helpers ∧ ∃ a, SignedWire.decode raw = some a ∧
    d.tx.payloadBytes = a.payload ∧ d.tx.signature = a.signature ∧
    d.tx.witness = .ed25519 a.key ∧ PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    Execution a.key ∧ status a.key = 0xffffffffffffffff ∧ Accepted a.key

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨helpers,a,w,p,sig,k,b,run,code⟩ := DeployDalekExecution.verified h
  exact ⟨helpers,a,w,p,sig,k,b,run,code,accepted run code⟩

#print axioms response
#print axioms decision
#print axioms accepted
#print axioms verified
end Fastpq.Security.DeployDalekWorkspace
