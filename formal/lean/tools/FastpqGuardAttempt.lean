import FastpqGuardChild
import FastpqGuardDenial
import FastpqGuardRootNative
import FastpqGuardLeafBridge

/-! Every exit carries the stack produced by the last instruction.
Projecting away local writes recovers the strict decision. -/
namespace Fastpq.Security.GuardAttempt
open WideStack (Stack)
open NoritoProof (Bytes)
open GuardOpening (Reg)
open StrictField (Fp)
open GuardSave (Bank)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def continueAt (t : Stack) (origin slide : Nat) : Option Reg → Option (Stack × Bool)
  | none => some (t,false)
  | some reg => GuardChild.run t reg origin slide

def later (t : Stack) (origin slide : Nat) : Option Reg → Option (Stack × Bool)
  | none => some (t,false)
  | some reg => (GuardProbeExit.run origin slide t reg).bind fun p => continueAt p.1 origin slide p.2

def run (s : Stack) (origin slide : Nat) (key : Bytes) (h : key.length = 32) :=
  (GuardDenial.run s key h).bind fun p => later p.1 origin slide p.2

private theorem ready (s t : Stack) (reg : Reg) (key : Bytes) (y : Fp)
    (ok : GuardOpening.Outcome s key y (some (t,reg))) : GuardOpening.Ready t reg y := by
  cases ok with
  | passed _ h _ => exact h

private theorem live (s t : Stack) (reg : Reg) (y : Fp) {a b : Option Fp}
    (ok : GuardPair.Report s y (some (t,reg)) a b) : ∃ r z, GuardPair.Live t reg y r z := by
  cases ok with
  | both _ _ r z h _ => exact ⟨r,z,h⟩

/-- On both early returns the decision projection ignores its bank.
When both probes succeed the bank comes from the decoded caller. -/
theorem refined (s : Stack) (origin slide : Nat) (key : Bytes) (h : key.length = 32) :
    ∃ (m : Stack) (child : Bank),
      run s origin slide key h = some (m,(GuardSequence.body origin slide s child key h).2) ∧
      ∀ i, 800 ≤ i → m i = s i := by
  obtain ⟨t,q,init,proj,safe⟩ := GuardDenial.executed s key h
  rw [run,init,Option.bind_some]
  cases q with
  | none =>
    refine ⟨t,fun _ => 0,?_,safe⟩
    rw [GuardSequence.body,← proj]
    rfl
  | some reg =>
    have beginAt := GuardOpening.executed s key h
    rw [← proj,Option.map_some] at beginAt
    have a := ready _ _ _ _ _ beginAt
    obtain ⟨b,p,probe,roots,kept⟩ := GuardProbeExit.executed origin slide _ _ _ a
    simp only [later,probe,Option.bind_some]
    cases p with
    | none =>
      refine ⟨b,fun _ => 0,?_,fun i hi => (kept i hi).trans (safe i hi)⟩
      rw [GuardSequence.body,← proj,Option.map_some,GuardSequence.proceed,← roots]
      rfl
    | some regs =>
      have report := GuardPair.reached origin slide _ _ _ a
      rw [← roots,Option.map_some] at report
      obtain ⟨r,z,ok⟩ := live _ _ _ _ report
      let bank := GuardChild.incoming origin slide (GuardDispatch.endState b regs (GuardRead.run key h) z)
      obtain ⟨m,eq,_,preserved⟩ := GuardSequence.completed b regs bank _ r z ok
      refine ⟨m,bank,?_,fun i hi => (preserved i hi).trans ((kept i hi).trans (safe i hi))⟩
      rw [GuardSequence.body,← proj,Option.map_some,GuardSequence.proceed,← roots,
        Option.map_some,GuardSequence.settle,continueAt,GuardChild.evaluated _ _ _ _ _ _ _ ok]
      simp only [eq,Option.getD_some] <;> exact eq

theorem executed (s : Stack) (origin slide : Nat) (key : Bytes) (h : key.length = 32) :
    ∃ m, run s origin slide key h = some (m,GuardStrict.run key h) ∧
      ∀ i, 800 ≤ i → m i = s i := by
  obtain ⟨m,bank,eq,safe⟩ := refined s origin slide key h
  rw [(GuardSequence.executed origin slide s bank key h).1] at eq
  exact ⟨m,eq,safe⟩

structure Checked : Prop where
  child : GuardChild.Checked
  opening : GuardDenial.Checked
  probes : GuardProbeExit.Checked
  roots : GuardRootNative.Checked
  leaves : GuardLeafBridge.Checked
  total : ∀ s origin slide key (h : key.length = 32),
    ∃ m, run s origin slide key h = some (m,GuardStrict.run key h) ∧
      ∀ i, 800 ≤ i → m i = s i

theorem checked : Checked :=
  ⟨GuardChild.checked,GuardDenial.checked,GuardProbeExit.checked,
    GuardRootNative.checked,GuardLeafBridge.checked,executed⟩

end Fastpq.Security.GuardAttempt
