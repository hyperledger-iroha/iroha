import FastpqDeployRootPair
import FastpqDeployValidatorFrames

/-! From either strict refusal site to the first instruction of the
validator's diagnostic path. Strict restores the validator's active
registers, while its caller's saved registers remain in the outer frame. -/
namespace Fastpq.Security.DeployOpeningReject
open GuardSave (Bank CPU set)
open WideStack (Stack)
open DeployWords (validateEntry strictEntry)
open DeployValidatorFrames (Layout frame bank)
open DeployRootPair (Outer)
open DeployValidate (resume)
set_option maxHeartbeats 150000
set_option maxRecDepth 16384

def Stop (slide : Nat) (t : CPU) : Prop :=
  t.pc = slide+strictEntry+4*492 ∨ (t.pc = slide+strictEntry+4*493 ∧ t.reg 0 = 0)

def strict (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+strictEntry+4*492 then DeployStrictExit.refuse slide t
  else DeployStrictExit.run slide t

def dispatch (slide : Nat) (v : CPU) : Option CPU :=
  if v.pc = resume slide then DeployValidate.jump 6 v else none

def run (slide : Nat) (t : CPU) := (strict slide t).bind (dispatch slide)

structure Diagnostic (m : Stack) (sp slide : Nat) (r : Bank) (u : CPU) : Prop where
  stack : u.sp = sp+816
  pc : u.pc = slide+validateEntry+4*9
  tag : u.reg 0 = 0
  restored : ∀ i, 19 ≤ i → i ≤ 30 → u.reg i = bank r sp slide i
  intact : DeployValidate.Intact m (sp+816) r u.mem
  outside : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → u.mem i = m i

variable {m : Stack} {sp slide : Nat} {r : Bank} {t u : CPU}

theorem saved (outer : Outer sp (frame m sp slide r) t) :
    DeployStrictExit.Intact (DeployValidatorFrames.outer m sp r) sp (bank r sp slide) t.mem ∧
    DeployValidate.Intact m (sp+816) r t.mem := by
  refine ⟨fun i lo _ => outer i (.inr lo),?_⟩
  intro i lo hi
  exact (outer i (by omega)).trans
    (GuardPowerCaller.outside .strict (DeployValidatorFrames.outer m sp r) sp (bank r sp slide) i
      (.inr (show sp+816 ≤ i by omega)))

/-- Both entries leave strict by the same return address and with the
same register bank. At word 493 the false tag has already been written. -/
theorem resumed (l : Layout sp slide) (stk : t.sp = sp)
    (outer : Outer sp (frame m sp slide r) t) (pos : Stop slide t) :
    strict slide t = some ⟨sp+816,resume slide,
      DeployStrictExit.reload (set t.reg 0 0) (bank r sp slide),t.mem⟩ := by
  have intact : DeployStrictExit.Intact (DeployValidatorFrames.outer m sp r)
      t.sp (bank r sp slide) t.mem := by rw [stk]; exact (saved outer).1
  have ret := DeployValidatorFrames.link r sp slide l
  rcases pos with clear|⟨skip,zero⟩
  · rw [strict,DeployStrictExit.selected clear,DeployStrictExit.refused _ _ _ _ clear intact,stk,ret]
  · have ne : t.pc ≠ slide+strictEntry+4*492 := by omega
    have same : set t.reg 0 0 = t.reg := by
      funext i
      by_cases h : i = 0 <;> simp [GuardSave.set,h,zero]
    simp only [strict,ne,↓reduceIte]
    rw [DeployStrictExit.exit _ _ _ _ skip intact,stk,ret,same]

theorem rejected (l : Layout sp slide) (stk : t.sp = sp)
    (outer : Outer sp (frame m sp slide r) t) (pos : Stop slide t) :
    ∃ u, run slide t = some u ∧ Diagnostic m sp slide r u ∧ u.mem = t.mem := by
  let v : CPU := ⟨sp+816,resume slide,DeployStrictExit.reload (set t.reg 0 0) (bank r sp slide),t.mem⟩
  have tag : v.reg 0 = 0 := (DeployStrictExit.restored (set t.reg 0 0) (bank r sp slide)).1
  have step : dispatch slide v = some {v with pc := slide+validateEntry+4*9} := by
    rw [dispatch,DeployStrictExit.selected (show v.pc = resume slide from rfl)]
    exact DeployValidate.diagnostic slide v rfl (by rw [tag];rfl)
  rw [run,resumed l stk outer pos,Option.bind_some]
  refine ⟨_,step,⟨rfl,rfl,tag,(DeployStrictExit.restored _ _).2,(saved outer).2,?_⟩,rfl⟩
  intro i hi
  exact (outer i (by omega)).trans (DeployValidatorFrames.untouched _ _ _ _ _ (by omega))

theorem Diagnostic.caller (d : Diagnostic m sp slide r u) (l : Layout sp slide) :
    u.reg 19 = r 0 ∧ (∀ i, 20 ≤ i → i ≤ 28 → u.reg i = r i) ∧
    (u.reg 29).toNat = sp+1200 ∧ (u.reg 30).toNat = resume slide := by
  refine ⟨d.restored 19 (by decide) (by decide),?_,?_,?_⟩
  · intro i lo hi
    rw [d.restored i (by omega) (by omega)]
    by_cases h : i = 20
    · subst i; rfl
    · exact DeployValidatorFrames.middle r sp slide i (by omega) hi
  · rw [d.restored 29 (by decide) (by decide)]
    have := l.room
    exact GuardPowerBytes.repr (by omega)
  · rw [d.restored 30 (by decide) (by decide)]
    exact DeployValidatorFrames.link r sp slide l

/-- The direct success suffix requires entry at word 7. -/
theorem Diagnostic.noSuccess (d : Diagnostic m sp slide r u) :
    DeployValidate.suffix slide u = none := by
  have ne : u.pc ≠ slide+validateEntry+4*7 := by have := d.pc;omega
  simp only [DeployValidate.suffix,ne,↓reduceIte]

#print axioms saved
#print axioms resumed
#print axioms rejected
#print axioms Diagnostic.caller
#print axioms Diagnostic.noSuccess
end Fastpq.Security.DeployOpeningReject
