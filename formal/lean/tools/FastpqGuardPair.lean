import FastpqGuardOpening
import FastpqGuardFactor
import FastpqGuardRootFrame
import FastpqGuardParent

/-! Both calls use the same indirect return slot. The first result must
survive the second call in four spilled words and X25. Only the second
result can be read from the indirect slot after the second tag test. -/
namespace Fastpq.Security.GuardPair
open WideStack (Stack get)
open StrictField (Fp)
open GuardOpening (Ready Reg Machine u e denom)
open GuardParent (state spill copy saved)
open GuardRootFrame (effect first second)
set_option maxRecDepth 24576
set_option maxHeartbeats 1600000

def retain (reg : Reg) (a : Stack) : Reg :=
  fun i => if i = 25 then saved a else reg i

def finish (reg : Reg) (a c : Stack) : Option Machine :=
  if second c then some (copy c,retain reg a) else none

/-- Stashing the fifth limb in X25 leaves the two saved pairs and
the absolute stack base unchanged. The second call still receives the
updated register file. -/
theorem after_stash (origin slide : Nat) (reg : Reg) (a s : Stack) (arg : Nat) :
    GuardRootFrame.execute ⟨origin,slide,retain reg a⟩ id s arg =
      GuardRootFrame.execute ⟨origin,slide,reg⟩ id s arg :=
  GuardRootFrame.same_execute ⟨origin,slide,retain reg a⟩ ⟨origin,slide,reg⟩ s arg rfl rfl

def probe (origin slide : Nat) (reg : Reg) (a b : Stack) : Option Machine :=
  (GuardRootFrame.execute ⟨origin,slide,retain reg a⟩ id b (reg 29 - 216)).bind (finish reg a)

def next (origin slide : Nat) (reg : Reg) (a : Stack) : Option Machine :=
  if first a then
    (GuardFactor.invoke (spill a) (reg 21) (reg 29)).bind (probe origin slide reg a)
  else none

def arrive (origin slide : Nat) (s : Stack) (reg : Reg) : Option Machine :=
  (GuardRootFrame.execute ⟨origin,slide,reg⟩ id s (reg 29 - 136)).bind (next origin slide reg)

structure Live (s : Stack) (reg : Reg) (y r z : Fp) : Prop where
  input : GuardWiring.inputA (state s reg) = (e y).raw
  element : GuardInlineOps.load (state s reg) 440 = (u y).raw
  firstRoot : GuardLive.rootBefore (state s reg) = r.raw
  offset : GuardInlineOps.load (state s reg) 216 = (e y).raw
  secondRoot : GuardInlineOps.load (state s reg) 256 = z.raw
  masks : GuardWiring.beforeA (state s reg) = state s reg
  bias : reg 20 = GuardCarry.base+1
  frame : reg 29 = 880

inductive Report (s : Stack) (y : Fp) : Option Machine → Option Fp → Option Fp → Prop where
  | left (q) : Report s y none none q
  | right (r) : Report s y none (some r) none
  | both (m reg r z) (live : Live m reg y r z) (kept : ∀ i, 800 ≤ i → m i = s i) :
      Report s y (some (m,reg)) (some r) (some z)

/-- The two low limbs already have their masks when control reaches
word 190. The spare register for the fifth limb is X25. -/
theorem masks (s t a : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y) :
    GuardWiring.beforeA (state t (retain reg a)) = state t (retain reg a) := by
  have eq : (fun i => if i = 26 then reg 22 % StrictField.B else
      if i = 19 then reg 23 % StrictField.B else retain reg a i) = retain reg a := by
    funext i
    by_cases k : i = 26
    · subst i; exact h.low.2.symm
    by_cases w : i = 19
    · subst i; exact h.low.1.symm
    simp only [k,w,↓reduceIte]
  exact congrArg (state t) eq

theorem surviving (origin slide : Nat) (s : Stack) (reg : Reg) (y r z : Fp) (h : Ready s reg y) :
    let a := effect ⟨origin,slide,reg⟩ s 744 (u y) (some r)
    let b := GuardFactor.effect (spill a) (denom y)
    let c := effect ⟨origin,slide,reg⟩ b 664 (GuardFactor.operand (denom y)) (some z)
    Live (copy c) (retain reg a) y r z ∧ ∀ i, 800 ≤ i → copy c i = s i := by
  intro a b c
  have hr : get a 616 40 = GuardPre.bytes r := GuardRootFrame.payload ..
  have hz : get c 616 40 = GuardPre.bytes z := GuardRootFrame.payload ..
  have hi (p : Nat) (lo : 360 ≤ p) (out : p+40 ≤ 560 ∨ 744 ≤ p) :
      get (copy c) p 40 = get s p 40 := by
    rw [GuardParent.copy_outside _ _ _ (by omega)]
    unfold c b a
    rw [GuardRootFrame.other _ _ _ _ _ _ _ (by omega) (by omega),
      GuardFactor.other _ _ _ _ (by omega),GuardParent.spill_outside _ _ _ (by omega),
      GuardRootFrame.other _ _ _ _ _ _ _ (by omega) (by omega)]
  refine ⟨⟨h.registers,GuardParent.load _ _ _ _ ?_,GuardParent.first _ _ _ ?_ ?_,
    GuardParent.load _ _ _ _ ?_,GuardParent.load _ _ _ _ ?_,masks s _ _ reg y h,h.bias,h.base.2⟩,?_⟩
  · exact (hi 744 (by decide) (by decide)).trans h.element
  · unfold c b
    rw [GuardParent.copy_outside _ _ _ (by decide),
      GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide),
      GuardFactor.other _ _ _ _ (by decide)]
    exact GuardParent.spill_eq a r hr
  · exact GuardParent.saved_eq a r hr
  · exact (hi 520 (by decide) (by decide)).trans h.offset
  · exact GuardParent.copy_eq c z hz
  · intro i k
    have rest : b i = spill a i :=
      (List.cons.inj (GuardFactor.other (spill a) (denom y) i 1 (by omega))).1
    unfold c
    rw [GuardParent.copy_at _ _ (by omega),
      GuardRootFrame.other_byte _ _ _ _ _ _ (by omega) (by omega),rest,
      GuardParent.spill_at _ _ (by omega)]
    exact GuardRootFrame.other_byte _ _ _ _ _ _ (by omega) (by omega)

theorem reached (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp) (h : Ready s reg y) :
    Report s y (arrive origin slide s reg) (GuardRoot.run (u y))
      (GuardRoot.run (GuardFactor.operand (denom y))) := by
  have ha : GuardPre.read s 744 = some (u y) := by
    rw [GuardPre.read,h.element,GuardPre.roundtrip]
  rw [arrive,h.base.2,show 880-136 = 744 by decide,
    GuardRootFrame.live _ _ _ _ ha (by decide),GuardRootFrame.returned _ _ _ _ ha,
    Option.bind_some,next,GuardRootFrame.first_eq]
  generalize GuardRoot.run (u y) = left
  cases left with
  | none => exact .left _
  | some r =>
    let a := effect ⟨origin,slide,reg⟩ s 744 (u y) (some r)
    have hd : get (spill a) 480 40 = GuardPre.bytes (denom y) := by
      unfold a
      rw [GuardParent.spill_outside _ _ _ (by decide),
        GuardRootFrame.other _ _ _ _ _ _ _ (by decide) (by decide),h.denominator]
    have hb := GuardFactor.result (spill a) (denom y)
    simp only [Option.isSome_some,↓reduceIte]
    rw [GuardFactor.returned _ _ _ _ h.base hd,
      Option.bind_some,probe,after_stash,h.base.2,show 880-216 = 664 by decide,
      GuardRootFrame.live _ _ _ _ hb (by decide),GuardRootFrame.returned _ _ _ _ hb,
      Option.bind_some,finish,GuardRootFrame.second_eq]
    generalize GuardRoot.run (GuardFactor.operand (denom y)) = right
    cases right with
    | none => exact .right r
    | some z =>
      have ok := surviving origin slide s reg y r z h
      exact .both _ _ _ _ ok.1 ok.2

end Fastpq.Security.GuardPair
