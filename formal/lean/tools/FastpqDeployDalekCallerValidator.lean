import FastpqDeployDalekCallerBody

/-! Compose the two real decisions of the validator. A strict pass
returns directly. A refusal runs the zero check, the required diagnostic
calls and the epilogue in the same caller stack. -/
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
open DeployDiagnosticBody (pc)
open DeployWords (oneEntry weightsEntry)
open DeployOpeningReject (Diagnostic)
open DeployValidatorStatus (Returned)
open DeployStrictExit (selected)

def diagnostic (v z : Volatile) (slide : Nat) (a : CPU) :=
  ((DeployDiagnosticZero.run slide a).bind (fun x => body slide x v z)).bind
    (DeployValidate.leave slide)

def continueAt (v z : Volatile) (slide : Nat) (a : CPU) :=
  if a.reg 0 = 0 then diagnostic v z slide a else some a

def run (v z : Volatile) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidatorDecision.run m sp slide r).bind (continueAt v z slide)

variable {key : Bytes} {caller : CPU}

theorem refused (v₁ v₂ : Volatile) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) (d : Diagnostic m sp slide r caller) :
    ∃ v, diagnostic v₁ v₂ slide caller = some v ∧ Returned m sp r v (status key false) := by
  have eq (i : Nat) (hi : i < sp+816-2176 ∨ sp+1216 ≤ i) := d.outside i (by omega)
  obtain ⟨bytes,weights⟩ := h.kept l eq
  have ptr : caller.reg 19 = r 0 := d.restored 19 (by decide) (by decide)
  obtain ⟨t,ht,pos,a,b,c⟩ := DeployDiagnosticZero.executed l.pages d.pc w
    (by rw [ptr];exact bytes) weights
  have stk := a.trans d.stack
  have arg := (c 19 (by decide) (by decide)).trans ptr
  have input : DeployDiagnosticBody.Input slide t key := by
    have top := l.safeWeights
    have sep := l.oneSep
    refine ⟨?_,by rw [stk];exact l.deep,l.pages,?_,?_,?_,?_,?_,?_⟩
    · rw [stk,c 29 (by decide) (by decide),d.restored 29 (by decide) (by decide)]
      have := l.room
      exact GuardPowerBytes.repr (n:=sp+816+384) (by omega)
    · unfold pc DeployWords.validateEntry;unfold weightsEntry at top;omega
    · rw [arg];exact h.input.input.keyAt.fits
    · rw [arg,stk];have := h.ptr;omega
    · rw [stk];omega
    · rw [b]
      refine Eq.trans ?_ h.input.input.img.one
      apply List.map_congr_left
      intro i hi
      have := List.mem_range.mp hi
      exact eq _ (by omega)
    · rw [arg,b];exact bytes
  obtain ⟨u,hu,out⟩ := executed input w pos v₁ v₂
  obtain ⟨v,hv,res⟩ := DeployValidatorStatus.exit d a b c out
  exact ⟨v,by rw [diagnostic,ht,Option.bind_some,hu,Option.bind_some,hv],res⟩


theorem continued (v₁ v₂ : Volatile) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) {b : Bool} (o : DeployLiftDecision.Result m sp slide r caller b) :
    ∃ v, continueAt v₁ v₂ slide caller = some v ∧ Returned m sp r v (status key b) := by
  cases o with
  | refused d =>
    rw [continueAt,selected d.tag]
    exact refused v₁ v₂ l w h d
  | passed a =>
    exact ⟨caller,by rw [continueAt,a.tag];rfl,a.sp_eq,a.pc,a.tag,a.restored,
      fun i hi => a.outside i (by omega)⟩


theorem validator (v z : Volatile) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) :
    ∃ t, run v z m sp slide r = some t ∧ Returned m sp r t (DeployDalekTotal.status key) ∧
      get t.mem (r 0).toNat 32 = key ∧ get t.mem (slide+weightsEntry) 16 = DeployWords.weights := by
  obtain ⟨a,ha,o,_⟩ := DeployValidatorDecision.executed l.toOpening w h.input
  obtain ⟨t,ht,res⟩ := continued v z l w h o
  refine ⟨t,by rw [run,ha,Option.bind_some,ht],?_,h.kept l res.outside⟩
  simp only [DeployDalekTotal.status,GuardDecision.result,w,↓reduceIte,GuardZero.correct key w]
  exact res

theorem decision (v z : Volatile) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) :
    ∃ t, run v z m sp slide r = some t ∧
      (GuardDecision.proceeds (t.reg 0) = true ↔ ∃ p, SignatureInput.decodePoint key = some p) := by
  obtain ⟨t,ht,ret,_⟩ := validator v z l w h
  exact ⟨t,ht,by rw [ret.value];exact DeployDalekTotal.decision key w⟩

#print axioms refused
#print axioms continued
#print axioms validator
#print axioms decision
end Fastpq.Security.DeployDalekCaller
