import FastpqDeployPacked
import FastpqDeployStrictCompare
import FastpqDeployStrictExit

/-! From word 460 of the deployed strict check to the caller. The comparison
branches over the zeroing instruction at 492. The incoming X30 at word 460
need not equal the return address saved by the prologue. -/
namespace Fastpq.Security.DeployStrictClose
open GuardSave (CPU Bank)
open WideStack (Stack)
open DeployPackSites (Layout Mapped)
open DeployStrictExit (Intact)
open StrictField (Fp)
open DeployStrictTail (value)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

def run (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU :=
  (((DeployStrictTail.run s sp slide r).bind (DeployPacked.run slide)).bind
    DeployStrictCompare.run).bind (DeployStrictExit.run slide)

def test (x : Fp) := GuardCompare.run (value x) GuardConstants.unit

structure Returned (s : Stack) (sp : Nat) (entry : Bank) (b : Bool) (t : CPU) : Prop where
  sp_eq : t.sp = sp+816
  pc : t.pc = (entry 30).toNat
  bit : t.reg 0 = if b then 1 else 0
  restored : ∀ i, 19 ≤ i → i ≤ 30 → t.reg i = entry i
  outside : ∀ i, (i < sp-512 ∨ sp ≤ i) → (i < sp+336 ∨ sp+376 ≤ i) →
    (i < sp+584 ∨ sp+624 ≤ i) → (i < sp+672 ∨ sp+704 ≤ i) → t.mem i = s i

theorem executed (orig s : Stack) (sp slide : Nat) (entry r : Bank) (x : Fp)
    (h : Layout sp slide) (lit : Mapped slide s) (save : Intact orig sp entry s)
    (ready : GuardPowerCopy.Ready .strict sp r) (arg : GuardPre.read s (sp+544) = some x) :
    ∃ t, run s sp slide r = some t ∧ Returned s sp entry (test x) t := by
  obtain ⟨w,mul,pos,stk,k,got,stable⟩ := DeployStrictTail.executed s sp slide r x
    h.low h.room h.code.1 ready arg
  have one : Mapped slide w.mem := lit.preserved h fun i hi =>
    stable i (by omega) (by omega) (by omega)
  have fp : w.reg 29 = (sp+800).toUInt64 := (k 29 (by decide) (by decide)).trans ready.2
  obtain ⟨v,pack,stack,atCmp,kept,mem⟩ := DeployPacked.both w sp slide (value x) h
    pos stk fp got one
  have frame : (v.reg 29).toNat = sp+800 := by
    rw [kept 29 (by decide) (by decide),fp]
    exact GuardPowerBytes.repr (by have := h.room;omega)
  obtain ⟨a,b⟩ := DeployPacked.buffers w.mem sp (value x)
  obtain ⟨u,cmp,donePC,stack',same,_,bit⟩ := DeployStrictCompare.compared v sp slide
    (value x) GuardConstants.unit atCmp stack frame (by rw [mem];exact a) (by rw [mem];exact b)
  have untouched (i : Nat) (ai : i < sp-512 ∨ sp ≤ i) (bi : i < sp+336 ∨ sp+376 ≤ i)
      (ci : i < sp+584 ∨ sp+624 ≤ i) (di : i < sp+672 ∨ sp+704 ≤ i) : u.mem i = s i := by
    rw [same,mem,DeployPacked.outside _ _ _ i (by omega) di]
    exact stable i ai bi ci
  have still : Intact orig u.sp entry u.mem := by
    rw [stack']
    intro i lo hi
    exact (untouched i (by omega) (by omega) (by omega) (by omega)).trans (save i lo hi)
  have exit := DeployStrictExit.exit orig entry slide u donePC still
  obtain ⟨keep,regs⟩ := DeployStrictExit.restored u.reg entry
  refine ⟨⟨u.sp+816,(entry 30).toNat,DeployStrictExit.reload u.reg entry,u.mem⟩,?_,congrArg (·+816) stack',rfl,keep.trans bit,regs,untouched⟩
  rw [run,mul,Option.bind_some,pack,Option.bind_some,cmp,Option.bind_some]
  exact exit

theorem predicate (up wp e : Fp) :
    test (GuardPowerMember.finalInput up wp e) = FiatPoint.preimage up wp e :=
  GuardField.final_eq up wp e

#print axioms executed
#print axioms predicate
end Fastpq.Security.DeployStrictClose
