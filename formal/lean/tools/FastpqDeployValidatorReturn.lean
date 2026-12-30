import FastpqDeployValidatorFrames

/-! Execute from strict word 460 to the validator's caller on success.
On failure stop at the start of the diagnostic path. -/
namespace Fastpq.Security.DeployValidatorReturn
open GuardSave (Bank CPU set)
open WideStack (Stack)
open StrictField (Fp)
open DeployValidatorFrames (Layout frame Cut bank)
open DeployPackSites (Mapped)
open DeployStrictClose (test)
open DeployValidate (resume)
open DeployWords (validateEntry strictEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 200000

def strict (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+strictEntry+4*460 then DeployStrictClose.run t.mem t.sp slide t.reg else none

def finish (slide : Nat) (t : CPU) :=
  (strict slide t).bind (DeployValidate.finish slide)

theorem resumed (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (t : CPU)
    (l : Layout sp slide) (lit : Mapped slide s) (c : Cut (frame s sp slide r) t sp slide x) :
    ∃ u, strict slide t = some u ∧
      DeployStrictClose.Returned t.mem sp (bank r sp slide) (test x) u ∧
      u.pc = resume slide ∧ DeployValidate.Intact s u.sp r u.mem := by
  obtain ⟨u,ran,out⟩ := DeployStrictClose.executed _ t.mem sp slide _ t.reg x l.strict
    (c.literal l lit) c.inner c.ready c.arg
  refine ⟨u,?_,out,out.pc.trans (DeployValidatorFrames.link r sp slide l),?_⟩
  · rw [strict,DeployStrictExit.selected c.pos,c.stack,ran]
  · rw [out.sp_eq]
    intro i lo hi
    exact (out.outside i (by omega) (by omega) (by omega) (by omega)).trans (c.outerSaved i lo hi)

structure Success (s : Stack) (sp : Nat) (r : Bank) (u : CPU) : Prop where
  sp_eq : u.sp = sp+1216
  pc : u.pc = (r 30).toNat
  tag : u.reg 0 = 0xffffffffffffffff
  restored : ∀ i, 19 ≤ i → i ≤ 30 → u.reg i = r i
  outside : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → u.mem i = s i

theorem success (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (t : CPU)
    (l : Layout sp slide) (lit : Mapped slide s) (c : Cut (frame s sp slide r) t sp slide x)
    (yes : test x = true) : ∃ u, finish slide t = some u ∧ Success s sp r u := by
  obtain ⟨u,ran,out,pc,intact⟩ := resumed s sp slide r x t l lit c
  have bit : (u.reg 0).toNat%2 = 1 := by rw [out.bit,yes];rfl
  have ret := DeployValidate.success s r slide u pc bit intact
  let b := GuardSave.reload (set u.reg 0 0xffffffffffffffff) (GuardSave.saved r)
  obtain ⟨ok,a,d,e,f,g⟩ := DeployValidate.restored u.reg r
  refine ⟨⟨u.sp+400,(r 30).toNat,b,u.mem⟩,?_,congrArg (·+400) out.sp_eq,rfl,ok,?_,?_⟩
  · rw [finish,ran,Option.bind_some];exact ret
  · intro i lo hi
    have parts : i = 19 ∨ i = 20 ∨ i = 29 ∨ i = 30 ∨ (21 ≤ i ∧ i ≤ 28) := by omega
    rcases parts with h|h|h|h|⟨h,j⟩
    · subst i;exact a
    · subst i;exact d
    · subst i;exact e
    · subst i;exact f
    · exact (g i h j).trans ((out.restored i lo hi).trans (DeployValidatorFrames.middle r sp slide i h j))
  · intro i h
    exact (out.outside i (by omega) (by omega) (by omega) (by omega)).trans
      ((c.kept i (by omega)).trans (DeployValidatorFrames.untouched s sp slide r i (by omega)))

theorem diagnostic (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (t : CPU)
    (l : Layout sp slide) (lit : Mapped slide s) (c : Cut (frame s sp slide r) t sp slide x)
    (no : test x = false) :
    ∃ u, strict slide t = some u ∧ u.reg 0 = 0 ∧
      DeployValidate.jump 6 u = some {u with pc := slide+validateEntry+4*9} ∧
      finish slide t = none := by
  obtain ⟨u,ran,out,pc,_⟩ := resumed s sp slide r x t l lit c
  have bit : u.reg 0 = 0 := by rw [out.bit,no];rfl
  have diag := DeployValidate.diagnostic slide u pc (by rw [bit];rfl)
  refine ⟨u,ran,bit,diag,?_⟩
  rw [finish,ran,Option.bind_some,DeployValidate.finish,DeployValidate.route,
    DeployStrictExit.selected pc,diag,Option.bind_some,DeployValidate.suffix]
  have ne : slide+validateEntry+4*9 ≠ slide+validateEntry+4*7 := by omega
  simp only [ne,↓reduceIte,Option.bind_none]

#print axioms resumed
#print axioms success
#print axioms diagnostic
end Fastpq.Security.DeployValidatorReturn
