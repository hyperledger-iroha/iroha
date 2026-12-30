import FastpqDeployPhysicalFront
import FastpqDeployPhysicalDispatch

/-! Stop the strict subroutine immediately before word 6 in its
caller. This separates the early rejection, which jumps directly to
word 9, from the return after the final comparison. Both cases now
expose the same validator continuation. -/
namespace Fastpq.Security.DeployPhysical
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardBuffer (Keeps)
open NoritoProof (Bytes)
open DeployMapped (Placement Argument)
open DeployFile (Ready fetch)
open DeployDalekMachine (State)
open DeployDalekCaller (Volatile overlay)
open DeployDalekCalls (top tag payload)
open DeployDiagnosticBody (pc Exit imm done)
open DeployWords (validate validateEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 450000

variable {disk m : Stack} {sp slide : Nat} {a b c : CPU} {s : State} {k : Bytes}

open DeployWords (strictEntry)
open DeployOpeningTrace (resume Output)
open DeployValidatorFrames (frame)
variable {r : Bank}

def first (slide : Nat) (t : CPU) :=
  (DeployOpening.run slide t).bind (DeployOpening.advance slide 153 DeployRootSegment.run)

def later (slide : Nat) (t : CPU) :=
  ((DeployLift.run slide t).bind (DeployStrictPrepare.run slide)).bind
    (DeployValidatorReturn.strict slide)

def strict (slide : Nat) (t : CPU) :=
  if t.pc = slide+strictEntry+4*187 then later slide t
  else DeployOpeningReject.strict slide t

def beginAt (m : Stack) (sp slide : Nat) (r : Bank) :=
  ((entry m sp slide r).bind (first slide)).bind (strict slide)

theorem splitBind {f : CPU → Option CPU} {o : Option CPU} (e : o.bind f = some b) :
    ∃ a, o = some a ∧ f a = some b := by
  cases o with
  | none => cases e
  | some a => exact ⟨a,rfl,e⟩

theorem later_eq (pos : a.pc = slide+strictEntry+4*187) :
    DeployValidatorDecision.resume slide a = (later slide a).bind (tail slide) := by
  rw [DeployValidatorDecision.resume,DeployStrictExit.selected pos]
  unfold later tail DeployLiftDecision.finish DeployLiftDecision.returnTo
  simp only [Option.bind_assoc]

theorem splitAt {x : StrictField.Fp} {z : DeployRootPair.Roots}
    (e : resume slide a = some b) (out : Output m sp slide r x b z)
    (res : DeployValidatorDecision.resume slide b = some c) :
    (strict slide a).bind (tail slide) = some c := by
  by_cases pos : a.pc = slide+strictEntry+4*187
  · rw [resume,DeployStrictExit.selected pos] at e
    cases Option.some.inj e
    rw [strict,DeployStrictExit.selected pos,← later_eq pos,res]
  rw [resume,otherwise pos,DeployOpeningReject.run] at e
  obtain ⟨u,call,d⟩ := splitBind e
  obtain ⟨_,pc'⟩ : u.pc = DeployValidate.resume slide ∧
      (b.pc = pc slide 7 ∨ b.pc = pc slide 9) := by
    unfold DeployOpeningReject.dispatch at d
    split at d
    · rename_i at6
      refine ⟨at6,?_⟩
      by_cases z : (u.reg 0).toNat%2 = 0
      · rw [DeployValidate.diagnostic slide u at6 z] at d
        rw [← Option.some.inj d];exact .inr rfl
      · rw [DeployValidate.accepted u (by omega)] at d
        rw [← Option.some.inj d]
        left
        change u.pc+4 = _
        rw [at6];rfl
    · cases d
  have ne : b.pc ≠ slide+strictEntry+4*187 := by
    unfold pc validateEntry at pc';unfold strictEntry;omega
  have at9 : b.pc = pc slide 9 := by
    cases z with
    | none => exact out.1.pc
    | some pair => exact (ne out.1.pc).elim
  rw [DeployValidatorDecision.resume,otherwise ne] at res
  have eq : b.pc = slide+validateEntry+4*9 := at9
  rw [strict,otherwise pos,call,Option.bind_some,tail,d,Option.bind_some,
    DeployLiftDecision.leave,DeployStrictExit.selected eq,res]

theorem reached (h : Image disk sp slide m) (arg : Argument k m sp r) :
    ∃ a b, beginAt m sp slide r = some a ∧ tail slide a = some b ∧
      DeployValidatorDecision.run m sp slide r = some b ∧
      DeployLiftDecision.Result m sp slide r b (GuardDecision.strict k) := by
  have l := h.layout.layout.toOpening
  have loaded := DeployMapped.loaded h.loaded.literals arg
  obtain ⟨u,early,out⟩ := DeployOpeningTrace.executed l arg.width loaded.input.input
  obtain ⟨t,last,result⟩ := DeployValidatorDecision.resumed l loaded.input out
  rw [DeployLiftDecision.decideKey k arg.width] at result
  have ref : DeployValidatorDecision.run m sp slide r = some t := by
    rw [DeployValidatorDecision.run,early,Option.bind_some,last]
  rw [DeployOpeningTrace.run,DeployOpeningTrace.through,DeployValidatorFrames.entered,
    Option.bind_some,DeployOpeningTrace.route] at early
  obtain ⟨a,start,e⟩ := splitBind early
  obtain ⟨b,step,finish⟩ := splitBind (splitAt e out last)
  have eq : first slide (frame m sp slide r) = some a := start
  refine ⟨b,t,?_,finish,ref,result⟩
  rw [beginAt,(entered h r).1,Option.bind_some,eq,Option.bind_some,step]

#print axioms splitBind
#print axioms later_eq
#print axioms splitAt
#print axioms reached
end Fastpq.Security.DeployPhysical
