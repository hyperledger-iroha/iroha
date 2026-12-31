import FastpqDeployDalekReturn
import FastpqDeployValidatorStatus

/-! The validator observes the option tag and the two comparison
registers. A zero tag needs no point data. The projection represents
the observed tag with a single byte in the caller's ratio slot. It
does not reconstruct the callee's unobserved memory. -/
namespace Fastpq.Security.DeployDalekProjection
open DeployDalekCalls
open DeployDalekMachine (State)
open NoritoProof (Bytes)
open GuardSave (Bank)
open WideStack (Stack)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
set_option maxRecDepth 20000
set_option maxHeartbeats 800000

def present (s : State) : UInt8 := if tag s = 0 then 0 else 1
def order (p : Bytes) :=
  let q := comparisons p
  DeployDalekReturn.result q.1 q.2

def code (key : Bytes) (s : State) :=
  GuardDecision.reason key (GuardDalekStore.tag (present s)) (order (payload s))

/-- Project the caller-visible outputs of the two diagnostic routines.
Leave the scratch contents and initial vector registers arbitrary. -/
def effects (sp : Nat) (scratch : Nat → Stack) (q : GuardCopy.Bank)
    (run : Bytes → State) : GuardBuffer.Effects :=
  { ratio := fun k => WideStack.put (scratch 31) (sp-176-304+176) [present (run k)]
    point := fun k => WideStack.put (scratch 31) 0 (payload (run k))
    comparisons := comparisons
    scratch := scratch
    vectors := q }

theorem expected (sp : Nat) (scratch : Nat → Stack) (q : GuardCopy.Bank)
    (run : Bytes → State) (key : Bytes) :
    (GuardStatus.expected (effects sp scratch q run) sp key).status = code key (run key) := by
  have len : (payload (run key)).length = 160 := by
    simp only [payload,DeployDalekMachine.bytes,List.length_map,List.length_range]
  have r := WideStack.readBack (scratch 31) 0 (payload (run key))
  rw [len] at r
  have atByte (p : Nat) (m : Stack) (x : UInt8) : WideStack.put m p [x] p = x := by
    simp [WideStack.put]
  have eq : GuardBuffer.flag (effects sp scratch q run) sp key = present (run key) := by
    exact atByte (sp-176-304+176) (scratch 31) _
  simp only [GuardStatus.expected,eq,code]
  simp only [GuardStatus.small,effects,r,order,DeployDalekReturn.result]

theorem inspection (p : Bytes) {b : UInt32}
    (ok : inspect (pointFrame p) (compareXY (pointFrame p)) = some b) :
    b = order p := by
  unfold inspect at ok
  dsimp only at ok
  split at ok
  · rename_i h
    rw [← Option.some.inj ok]
    exact DeployDalekReturn.projected _ h.1 h.2.1 h.2.2.1
  · cases ok

theorem measured (key : Bytes) (s : State) {a : UInt64} {b : UInt32}
    (ok : DeployDalekCalls.measure s = some (a,b)) :
    code key s = GuardDecision.reason key a b := by
  unfold DeployDalekCalls.measure at ok
  split at ok
  · rename_i z
    cases ok
    simp only [code,present,z,↓reduceIte,GuardDalekStore.tag,GuardDecision.reason]
  · rename_i nz
    split at ok
    · obtain ⟨v,h,eq⟩ := Option.map_eq_some_iff.mp ok
      cases eq
      simp only [inspection _ h,code,present,nz,↓reduceIte,show GuardDalekStore.tag 1 = 1 from rfl]
    · cases ok

theorem observed (key : Bytes) {a : UInt64} {b : UInt32}
    (ok : diagnostic key = some (a,b)) :
    code key (decompressed key) = GuardDecision.result key a b := by
  rw [GuardDecision.classification]
  unfold diagnostic at ok
  dsimp only at ok
  split at ok
  · exact measured _ _ ok
  · cases ok

variable {m : Stack} {sp slide : Nat} {r : Bank} {key : Bytes}

def run (scratch : Nat → Stack) (q : GuardCopy.Bank) (m : Stack) (sp slide : Nat) (r : Bank) :=
  DeployValidatorStatus.run (effects (sp+816) scratch q decompressed) m sp slide r

theorem executed (scratch : Nat → Stack) (q : GuardCopy.Bank)
    (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    ∃ v, run scratch q m sp slide r = some v ∧
      Returned m sp r v (code key (decompressed key)) ∧
      WideStack.get v.mem (r 0).toNat 32 = key := by
  obtain ⟨v,hv,ret,kept,_⟩ := DeployValidatorStatus.executed
    (effects (sp+816) scratch q decompressed) l w h
  rw [expected] at ret
  exact ⟨v,hv,ret,kept⟩

theorem returned (scratch : Nat → Stack) (q : GuardCopy.Bank)
    (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r)
    {a : UInt64} {b : UInt32} (ok : diagnostic key = some (a,b)) :
    ∃ v, run scratch q m sp slide r = some v ∧
      Returned m sp r v (GuardDecision.result key a b) ∧
      WideStack.get v.mem (r 0).toNat 32 = key := by
  rw [← observed key ok]
  exact executed scratch q l w h

theorem point (key : Bytes) :
    GuardDecision.proceeds (code key (decompressed key)) = true ↔
      ∃ p, SignatureInput.decodePoint key = some p := by
  rw [code,← GuardDecision.classification,GuardDecision.observed,GuardDecision.point]

#print axioms expected
#print axioms inspection
#print axioms measured
#print axioms observed
#print axioms executed
#print axioms returned
#print axioms point
end Fastpq.Security.DeployDalekProjection
