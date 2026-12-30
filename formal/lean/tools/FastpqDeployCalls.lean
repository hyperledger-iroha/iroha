import FastpqDeployPower

/-! Arithmetic immediately following a deployed power call. Dispatch
uses the returned PC and operands in the register bank. -/
namespace Fastpq.Security.DeployCalls
open StrictField (Fp)
open GuardSave (CPU Bank)
open GuardPre (write read)
open DeployWords (squareNEntry productEntry)
open DeployPower (targets)
open GuardPowerSteps (Kept)
set_option maxHeartbeats 140000
set_option maxRecDepth 16384

def product (slide : Nat) (s : CPU) :=
  if s.pc = slide+productEntry then
    GuardPowerLeaves.multiply s.mem s.sp (targets slide).mulSlide s.reg
  else none

def square (slide : Nat) (s : CPU) :=
  if s.pc = slide+squareNEntry then
    GuardPowerLeaves.repeatSquare s.mem s.sp (targets slide).sqSlide s.reg
  else none

theorem kept {r u t : Bank} (a : Kept r u) (b : Kept u t) : Kept r t :=
  fun i h n => (b i h n).trans (a i h n)

theorem multiply (s : CPU) (slide p q d link : Nat) (x y : Fp)
    (target : s.pc = slide+productEntry) (low : 16 ≤ s.sp)
    (hp : (s.reg 0).toNat = p) (hq : (s.reg 1).toNat = q)
    (hd : (s.reg 8).toNat = d) (ret : (s.reg 30).toNat = link)
    (a : s.sp ≤ p) (b : s.sp ≤ q) (c : s.sp ≤ d)
    (left : read s.mem p = some x) (right : read s.mem q = some y) :
    ∃ r, product slide s = some ⟨s.sp,link,r,
        write (GuardLeafFrame.save s.mem s.sp s.reg) d (GuardProduct.run x y)⟩ ∧
      Kept s.reg r ∧ (r 30).toNat = link := by
  obtain ⟨r,run,k⟩ := GuardPowerLeaves.product s.mem s.sp (targets slide).mulSlide s.reg x y low
    (by rw [hp];exact a) (by rw [hq];exact b) (by rw [hd];exact c)
    (by rw [hp];exact left) (by rw [hq];exact right)
  rw [hd,ret] at run
  exact ⟨r,by simp only [product,target,↓reduceIte,run],fun i h _ => k i h,
    by rw [k 30 (by decide),ret]⟩

theorem once (s : CPU) (slide p d link : Nat) (x : Fp)
    (target : s.pc = slide+squareNEntry) (low : 16 ≤ s.sp)
    (hp : (s.reg 1).toNat = p) (hd : (s.reg 0).toNat = d) (n : (s.reg 2).toNat = 1)
    (ret : (s.reg 30).toNat = link) (a : s.sp ≤ p) (b : s.sp ≤ d)
    (left : read s.mem p = some x) :
    ∃ r, square slide s = some ⟨s.sp,link,r,
        write (write (GuardLeafFrame.save s.mem s.sp s.reg) p (GuardField.once x)) d (GuardField.once x)⟩ ∧
      Kept s.reg r ∧ (r 30).toNat = link := by
  obtain ⟨r,run,k⟩ := GuardPowerLeaves.square s.mem s.sp (targets slide).sqSlide s.reg x 1 low
    (by rw [hd];exact b) (by rw [hp];exact a) n (by decide) (by decide) (by rw [hp];exact left)
  rw [hd,hp,ret] at run
  exact ⟨r,by simp only [square,target,↓reduceIte];exact run,fun i h _ => k i h,
    by rw [k 30 (by decide),ret]⟩

theorem source {k s sp slide r x t} (out : DeployPower.Resumed k s sp slide r x t) :
    read t.mem (sp+GuardPowerCaller.output k) = some (GuardPower.run x) := by
  rw [GuardPre.read,out.bytes,GuardPre.roundtrip,GuardPower.correct]

theorem unchanged {k s sp slide r x t} (out : DeployPower.Resumed k s sp slide r x t)
    (p : Nat) (lo : sp ≤ p)
    (a : p+40 ≤ sp+GuardPowerCaller.input k ∨ sp+GuardPowerCaller.input k+40 ≤ p)
    (b : p+40 ≤ sp+GuardPowerCaller.output k ∨ sp+GuardPowerCaller.output k+40 ≤ p) :
    read t.mem p = read s p := by
  have eq : WideStack.get t.mem p 40 = WideStack.get s p 40 := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact DeployPower.footprint k s sp slide r x t out _ (by omega) (by omega) (by omega)
  rw [GuardPre.read,eq]
  rfl

#print axioms multiply
#print axioms once
#print axioms unchanged
end Fastpq.Security.DeployCalls
