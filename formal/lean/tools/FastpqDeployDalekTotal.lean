import FastpqDeployDalekCompletion
import FastpqDeployDalekProjection

/-! Exact result of the two diagnostic routines on their defined
frames. Only the present branch inspects the point. The projected
caller returns the corresponding status for every key of width 32. -/
namespace Fastpq.Security.DeployDalekTotal
open DeployDalekCalls
open DeployDalekSimulation (Complete)
open DeployDalekMachine (State)
open DeployDalekProjection (order)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 1200000

def answer (s : State) : UInt64 × UInt32 :=
  (if tag s = 0 then 0 else 1, if tag s = 0 then 0 else order (payload s))

theorem measured {t s : State} (h : Complete t s) :
    measure s = some (answer s) := by
  rcases h.status with z|⟨one,ready⟩
  · simp only [DeployDalekCalls.measure,answer,z,↓reduceIte]
  · have len : (payload s).length = 160 := by
      simp only [payload,DeployDalekMachine.bytes,List.length_map,List.length_range]
    obtain ⟨b,hb⟩ := DeployDalekSimulation.small (payload s) len
    have eq := DeployDalekProjection.inspection (payload s) hb
    simp only [DeployDalekCalls.measure,answer,one,Nat.one_ne_zero,ready,↓reduceIte,hb,eq,Option.map_some]

theorem bounded {t s : State} (h : Complete t s) : tag s ≤ 1 := by
  rcases h.status with z|⟨one,_⟩ <;> omega

theorem exactResult (key : Bytes) (w : key.length = 32) :
    diagnostic key = some (answer (decompressed key)) := by
  have h := DeployDalekSimulation.complete key w
  simp only [diagnostic,w,h.ok,h.preserved,h.option,bounded h,and_self,↓reduceIte]
  exact measured h

theorem total (key : Bytes) (w : key.length = 32) :
    ∃ a b, diagnostic key = some (a,b) :=
  ⟨_,_,exactResult key w⟩

theorem domain (key : Bytes) : (diagnostic key).isSome = true ↔ key.length = 32 := by
  constructor
  · intro ok
    by_cases wrong : key.length = 32
    · exact wrong
    simp only [diagnostic,wrong,false_and,↓reduceIte] at ok
    cases ok
  · intro w
    rw [exactResult key w];rfl

def status (key : Bytes) :=
  let ab := answer (decompressed key)
  GuardDecision.result key ab.1 ab.2

theorem projected (key : Bytes) (ab : UInt64 × UInt32) (h : diagnostic key = some ab) :
    DeployDalekProjection.code key (decompressed key) = GuardDecision.result key ab.1 ab.2 := by
  cases ab
  exact DeployDalekProjection.observed key h

theorem observed (key : Bytes) (w : key.length = 32) :
    DeployDalekProjection.code key (decompressed key) = status key :=
  projected key (answer (decompressed key)) (exactResult key w)

theorem decision (key : Bytes) (w : key.length = 32) :
    GuardDecision.proceeds (status key) = true ↔
      ∃ p, SignatureInput.decodePoint key = some p := by
  rw [← observed key w]
  exact DeployDalekProjection.point key

theorem returned {key : Bytes} {sp slide : Nat} {m : WideStack.Stack} {r : GuardSave.Bank}
    (scratch : Nat → WideStack.Stack) (q : GuardCopy.Bank)
    (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    ∃ v, DeployDalekProjection.run scratch q m sp slide r = some v ∧
      Returned m sp r v (status key) ∧ WideStack.get v.mem (r 0).toNat 32 = key :=
  by
    rw [← observed key w]
    exact DeployDalekProjection.executed scratch q l w h

#print axioms measured
#print axioms exactResult
#print axioms total
#print axioms domain
#print axioms observed
#print axioms decision
#print axioms returned
end Fastpq.Security.DeployDalekTotal
