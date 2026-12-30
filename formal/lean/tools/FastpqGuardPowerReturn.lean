import FastpqGuardPowerBody
import FastpqGuardPowerInput

/-! From entry through RET. The lower 512 bytes include the 16-byte
spill of the innermost call. Above the caller SP only the 40 output
bytes change. No initial values are required in the private stack. -/
namespace Fastpq.Security.GuardPowerReturn
open StrictField (Fp)
open GuardSave (Bank CPU)
open WideStack (Stack)
open GuardPowerBytes
open GuardPowerSteps (Targets Live Kept computed)
open GuardPowerFrame (active save reload)
set_option maxHeartbeats 180000
set_option maxRecDepth 16384

def run (targets : Targets) (ops : List GuardPower.Op) (s : CPU) : Option CPU := do
  let head ← GuardPowerFrame.enterAt s.mem (s.sp-496) s.pc s.reg
  let t ← ops.foldlM (GuardPowerSteps.step targets) head
  GuardSave.run t (GuardText.pow58.drop 125)

def Restored (r t : Bank) := ∀ i, 19 ≤ i → t i = r i

theorem restores (r t : Bank) (base : Nat) (kept : Kept (active r base) t) :
    Restored r (reload t r) := by
  intro i hi
  by_cases a : i = 19
  · subst i; rfl
  by_cases b : i = 20
  · subst i; rfl
  by_cases c : i = 21
  · subst i; rfl
  by_cases d : i = 22
  · subst i; rfl
  by_cases e : i = 29
  · subst i; rfl
  by_cases f : i = 30
  · subst i; rfl
  rw [(GuardPowerFrame.restored t r).2.2.2.2.2.2 i a b c d e f,kept i hi f]
  exact (GuardPowerFrame.active_values r base).2.2.2.2 i a b c e

theorem saved (a : Area) (s t : Stack) (r : Bank) (h : Fixed a (save s a.base r) t)
    (i : Nat) (lo : a.base+448 ≤ i) (hi : i < a.base+496) : t i = save s a.base r i :=
  h i (by have := a.dstAbove;omega)

theorem effect (a : Area) (s t : Stack) (r : Bank) (h : Fixed a (save s a.base r) t)
    (x : Fp) (out : WideStack.get t a.dst 40 = GuardPre.bytes x) (i : Nat)
    (outside : i < a.base-16 ∨ a.base+496 ≤ i) : t i = GuardPre.write s a.dst x i := by
  by_cases other : i < a.dst ∨ a.dst+40 ≤ i
  · rw [GuardPowerLeaves.outside _ _ _ _ other,h i (by omega),
      GuardPowerFrame.outside _ _ _ _ (by omega)]
  have le : a.dst ≤ i := by omega
  have len : i-a.dst < (List.range 40).length := by rw [List.length_range];omega
  rw [GuardPre.write,← out,WideStack.put,WideStack.get]
  simp only [le,↓reduceIte,List.getElem?_map,List.getElem?_eq_getElem len,
    List.getElem_range,Option.map_some,Option.getD_some,Nat.add_sub_of_le le]

structure Returned (a : Area) (s t : CPU) (x : Fp) : Prop where
  sp : t.sp = s.sp
  pc : t.pc = (s.reg 30).toNat
  reg : Restored s.reg t.reg
  out : WideStack.get t.mem a.dst 40 = GuardPre.bytes (FiatPoint.pow58 x)
  mem : ∀ i, i < s.sp-512 ∨ s.sp ≤ i → t.mem i = GuardPre.write s.mem a.dst (FiatPoint.pow58 x) i

theorem returned (targets : Targets) (a : Area) (s : CPU) (x : Fp)
    (sp : s.sp = a.base+496) (x0 : (s.reg 0).toNat = a.src) (x8 : (s.reg 8).toNat = a.dst)
    (pc : s.pc+520 < 2^64) (raw : GuardPre.read s.mem a.src = some x) :
    ∃ t, run targets GuardPower.body s = some t ∧ Returned a s t x := by
  let r := active s.reg a.base
  let start : CPU := ⟨a.base,s.pc+4*8,r,save s.mem a.base s.reg⟩
  have room := a.srcAbove
  have endAt := a.srcEnd
  have live : Live a start :=
    ⟨rfl,x0,x8,GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega)⟩
  obtain ⟨t,steps,hsp,hpc,keep,fixed,out⟩ := computed targets live x
    (initial s.reg (GuardPowerInput.raw raw)) x0 (by change s.pc+4*8+4*117 < _;omega)
  rw [GuardPower.correct] at out
  have tail := GuardPowerFrame.returnedAt s.mem t.mem a.base s.pc s.reg t.reg
    (saved a s.mem t.mem s.reg fixed)
  have cont : t.pc = s.pc+4*125 := by rw [hpc]
  have epilogue : GuardSave.run t (GuardText.pow58.drop 125) =
      some ⟨a.base+496,(s.reg 30).toNat,reload t.reg s.reg,t.mem⟩ := by
    have same : (⟨a.base,s.pc+4*125,t.reg,t.mem⟩ : CPU) = t := by rw [← hsp,← cont]
    unfold GuardPowerFrame.leaveAt at tail
    rw [same] at tail
    exact tail
  refine ⟨⟨a.base+496,(s.reg 30).toNat,reload t.reg s.reg,t.mem⟩,?_,sp.symm,rfl,restores _ _ _ keep,out,?_⟩
  · unfold run
    rw [sp,Nat.add_sub_cancel,GuardPowerFrame.enteredAt]
    unfold start r at steps
    simp only [bind,Option.bind_some,steps]
    exact epilogue
  · intro i hi
    exact effect a s.mem t.mem s.reg fixed _ out i (by omega)

#print axioms restores
#print axioms effect
#print axioms returned
end Fastpq.Security.GuardPowerReturn
