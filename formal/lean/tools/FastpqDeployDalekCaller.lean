import FastpqDeployDalekCallerValidator
import FastpqDeployDalekWorkspace

/-! Bind the live validator result to the exact Ed25519 key in the
signed transaction. Both register and stack projections hold for every
legal layout and both choices of live vector bank and flags. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}
open AuthenticatedExecution (Evidence)
open DeployValidatorStatus (Returned)

structure Checked (k : Bytes) : Prop where
  direct : ∀ x y m sp slide r, Layout sp slide → Loaded k m sp slide r →
    ∃ v, run x y m sp slide r = some v ∧ Returned m sp r v (DeployDalekTotal.status k) ∧
      get v.mem (r 0).toNat 32 = k ∧
      get v.mem (slide+DeployWords.weightsEntry) 16 = DeployWords.weights
  decision : ∀ x y m sp slide r, Layout sp slide → Loaded k m sp slide r →
    ∃ v, run x y m sp slide r = some v ∧
      (GuardDecision.proceeds (v.reg 0) = true ↔ ∃ p, SignatureInput.decodePoint k = some p)
  localCall : ∀ s, DeployDalekCopy.KeySource s → Bounded s → s.ok = true →
    bytes s.mem (s.raw 19) 32 = k → Decoded k (keyEntry s) (unpack (keyEntry s))

theorem checked (len : k.length = 32) : Checked k := by
  refine ⟨fun x y _ _ _ _ l h => validator x y l len h,
    fun x y _ _ _ _ l h => decision x y l len h,?_⟩
  intro s src b ok input
  have entry := (staged src b ok).1
  rw [input] at entry
  exact decoded entry len

theorem accepted (c : Checked k) (ok : DeployDalekTotal.status k = 0xffffffffffffffff)
    (x y : Volatile) (l : Layout sp slide) (h : Loaded k m sp slide r) :
    ∃ v, run x y m sp slide r = some v ∧ Returned m sp r v 0xffffffffffffffff ∧
      get v.mem (r 0).toNat 32 = k := by
  obtain ⟨v,hv,out,bytes,_⟩ := c.direct x y _ _ _ _ l h
  rw [ok] at out
  exact ⟨v,hv,out,bytes⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  DeployDalekWorkspace.Verified raw d ∧
    ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
      d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
      PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧ Checked a.key ∧
      ∀ x y m sp slide r, Layout sp slide → Loaded a.key m sp slide r →
        ∃ v, run x y m sp slide r = some v ∧ Returned m sp r v 0xffffffffffffffff ∧
          get v.mem (r 0).toNat 32 = a.key

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  have prev := DeployDalekWorkspace.verified h
  refine ⟨prev,?_⟩
  obtain ⟨_,a,w,body,sig,k,b,exec,code,_⟩ := prev
  have c := checked ((DeployDalekExecution.iff_width a.key).mp exec)
  exact ⟨a,w,body,sig,k,b,c,fun x y _ _ _ _ l load => accepted c code x y l load⟩

#print axioms checked
#print axioms accepted
#print axioms verified
end Fastpq.Security.DeployDalekCaller
