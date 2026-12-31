import FastpqDeployLiftSites

/-! Shared leaf effects on the absolute stack. A product's first operand
may be a mapped field below SP. The nested save occupies [SP−16, SP).
The square writes both its input and output. -/
namespace Fastpq.Security.DeployLiftLeaf
open StrictField (Fp)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open GuardPowerBytes (repr)
open GuardPowerSteps (Kept)
open GuardPre (read write)
open DeployStrictTail (pc top)
open DeployWords (squareNEntry productEntry)
open DeployLiftSites (product square)
set_option maxRecDepth 16384
set_option maxHeartbeats 240000

def mulCall (slide i n : Nat) (s : CPU) : Option CPU :=
  if s.pc = pc slide i then (DeployPackSites.issue i n s).bind (DeployCalls.product slide)
  else none

def sqCall (slide i : Nat) (s : CPU) : Option CPU :=
  if s.pc = pc slide i then (DeployStrictTail.issue s i).bind (DeployCalls.square slide)
  else none

def Fixed (sp d : Nat) (m t : Stack) :=
  ∀ i, (i < sp-16 ∨ sp ≤ i) → (i < d ∨ d+40 ≤ i) → t i = m i

def Both (sp d : Nat) (m t : Stack) :=
  ∀ i, (i < sp-16 ∨ sp ≤ i) → (i < d ∨ d+40 ≤ i) →
      (i < sp+336 ∨ sp+376 ≤ i) → t i = m i

theorem same {s t : Stack} {p : Nat} (h : ∀ i, p ≤ i → i < p+40 → t i = s i) :
    read t p = read s p := by
  unfold GuardPre.read
  apply congrArg GuardPre.parse
  apply List.map_congr_left
  intro i hi
  have b := List.mem_range.mp hi
  exact h _ (by omega) (by omega)

theorem Fixed.readAt {sp d p m t} (h : Fixed sp d m t) (above : sp ≤ p)
    (other : p+40 ≤ d ∨ d+40 ≤ p) : read t p = read m p :=
  same fun i a b => h i (by omega) (by omega)

private theorem selected {c : Prop} [Decidable c] (hc : c) {α : Type} {x y : α} :
    (if c then x else y) = x := by simp [hc]

theorem multiply (s : CPU) (sp slide i n d p q link : Nat) (x y : Fp)
    (pos : s.pc = pc slide i) (low : 736 ≤ sp) (room : sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (linkBound : link ≤ 475)
    (dest : sp ≤ d ∧ d+40 ≤ sp+816) (left : p+40 ≤ sp-16 ∨ sp ≤ p)
    (leftEnd : p+40 ≤ 2^64) (right : sp ≤ q ∧ q+40 ≤ sp+816)
    (setup : DeployPackSites.issue i n s =
      some ⟨sp,slide+productEntry,product s.reg d p q (pc slide link),s.mem⟩)
    (a : read s.mem p = some x) (b : read s.mem q = some y) :
    ∃ t, mulCall slide i n s = some t ∧ t.sp = sp ∧ t.pc = pc slide link ∧
      Kept s.reg t.reg ∧ read t.mem d = some (GuardProduct.run x y) ∧ Fixed sp d s.mem t.mem := by
  let r := product s.reg d p q (pc slide link)
  have hp : (r 0).toNat = p := repr (by omega)
  have hq : (r 1).toNat = q := repr (by omega)
  have hd : (r 8).toNat = d := repr (by omega)
  have ret : (r 30).toNat = pc slide link := repr (top valid link linkBound)
  obtain ⟨w,done,k⟩ := DeployRootInput.product s.mem sp (DeployPower.targets slide).mulSlide
    r x y (by omega) (by rw [hp];exact left) (by rw [hq];exact right.1)
    (by rw [hd];exact dest.1) (by rw [hp];exact a) (by rw [hq];exact b)
  rw [hd,ret] at done
  rw [mulCall,selected pos,setup,Option.bind_some]
  have keep : Kept s.reg r := by
    intro j ge ne
    simp only [r,product,GuardSave.set,ne,show j ≠ 8 by omega,show j ≠ 0 by omega,
      show j ≠ 1 by omega,↓reduceIte]
  have call : DeployCalls.product slide ⟨sp,slide+productEntry,r,s.mem⟩ =
      some ⟨sp,pc slide link,w,write (GuardLeafFrame.save s.mem sp r) d (GuardProduct.run x y)⟩ := by
    simp only [DeployCalls.product,↓reduceIte];exact done
  refine ⟨_,call,rfl,rfl,DeployCalls.kept keep (fun i h _ => k i h),GuardPre.stored ..,?_⟩
  intro j h away
  exact (GuardPowerLeaves.outside _ d _ j away).trans
    (GuardLeafFrame.outside_byte _ sp _ j (by omega) h)

theorem once (s : CPU) (slide i d link : Nat) (x : Fp)
    (pos : s.pc = pc slide i) (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (linkBound : link ≤ 475)
    (dest : s.sp+376 ≤ d ∧ d+40 ≤ s.sp+816)
    (setup : DeployStrictTail.issue s i =
      some ⟨s.sp,slide+squareNEntry,square s.reg d (s.sp+336) (pc slide link),s.mem⟩)
    (a : read s.mem (s.sp+336) = some x) :
    ∃ t, sqCall slide i s = some t ∧ t.sp = s.sp ∧ t.pc = pc slide link ∧ Kept s.reg t.reg ∧
      read t.mem (s.sp+336) = some (GuardField.once x) ∧ read t.mem d = some (GuardField.once x) ∧
      Both s.sp d s.mem t.mem := by
  let r := square s.reg d (s.sp+336) (pc slide link)
  have keep : Kept s.reg r := by
    intro j ge ne
    simp only [r,square,GuardSave.set,ne,show j ≠ 2 by omega,show j ≠ 0 by omega,
      show j ≠ 1 by omega,↓reduceIte]
  obtain ⟨w,call,k,_⟩ := DeployCalls.once ⟨s.sp,slide+squareNEntry,r,s.mem⟩ slide
    (s.sp+336) d (pc slide link) x rfl (by show 16 ≤ s.sp;omega)
    (repr (by omega)) (repr (by omega)) rfl (repr (top valid link linkBound))
    (Nat.le_add_right ..) (by show s.sp ≤ d;omega) a
  rw [sqCall,selected pos,setup,Option.bind_some]
  refine ⟨_,call,rfl,rfl,DeployCalls.kept keep k,?_,GuardPre.stored ..,?_⟩
  · exact (GuardPre.other _ (s.sp+336) d _ (by omega)).trans (GuardPre.stored ..)
  · intro j h away tmp
    exact (GuardPowerLeaves.outside _ d _ j away).trans
      ((GuardPowerLeaves.outside _ (s.sp+336) _ j tmp).trans
        (GuardLeafFrame.outside_byte _ s.sp _ j (by omega) h))

#print axioms same
#print axioms Fixed.readAt
#print axioms selected
#print axioms multiply
#print axioms once
end Fastpq.Security.DeployLiftLeaf
