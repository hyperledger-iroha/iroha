import FastpqDeployLiftLeaf

/-! Deployed strict 245–253, 298–301, 370–373 and 400–412.
Every succeeding call consumes the preceding returned state. The literal
operands are read from the same stack image after the previous writes.
A square writes back the temporary as well as the result. -/
namespace Fastpq.Security.DeployLiftCalls
open GuardSave (CPU)
open GuardPowerSteps (Kept)
open StrictField (Fp)
open GuardPre (read)
open DeployWords (strictEntry productEntry coefficientEntry slopeEntry)
open DeployLiftSites
open DeployLiftLeaf (mulCall sqCall multiply once)
open WideStack (Stack get)
local notation "sq" => GuardField.once
local notation "mul" => GuardProduct.run
set_option maxHeartbeats 440000
set_option maxRecDepth 16384

def run245 (slide : Nat) (s : CPU) :=
  (sqCall slide 245 s).bind (mulCall slide 249 5)

def run298 (slide : Nat) (s : CPU) := mulCall slide 298 4 s

def run370 (slide : Nat) (s : CPU) := sqCall slide 370 s

def run400 (slide : Nat) (s : CPU) :=
  ((mulCall slide 400 4 s).bind (mulCall slide 404 5)).bind (mulCall slide 409 4)

theorem literals :
    DeployWords.coefficient = GuardPre.bytes GuardConstants.coefficient ∧
    DeployWords.slope = GuardPre.bytes GuardConstants.slope := ⟨rfl,rfl⟩

private theorem image (s t : Stack) (p : Nat) (x : Fp)
    (img : get s p 40 = GuardPre.bytes x)
    (kept : ∀ i, p ≤ i → i < p+40 → t i = s i) : read t p = some x := by
  rw [DeployLiftLeaf.same kept,GuardPre.read,img,GuardPre.roundtrip]

theorem at245 (slide : Nat) (s : CPU) (x : Fp) (pos : s.pc = slide+strictEntry+4*245)
    (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (pages : slide%4096 = 0)
    (safe : slide+coefficientEntry+40 ≤ 2^64)
    (sep : slide+coefficientEntry+40 ≤ s.sp-736 ∨ s.sp+816 ≤ slide+coefficientEntry)
    (img : get s.mem (slide+coefficientEntry) 40 = DeployWords.coefficient)
    (src : read s.mem (s.sp+336) = some x) :
    ∃ t, run245 slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*254 ∧
      Kept s.reg t.reg ∧
      read t.mem (s.sp+336) = some (mul GuardConstants.coefficient (sq x)) ∧
      read t.mem (s.sp+624) = some (sq x) ∧
      ∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+336) ∨
        (s.sp+376 ≤ i ∧ i < s.sp+624) ∨ s.sp+664 ≤ i → t.mem i = s.mem i := by
  obtain ⟨u,first,stk,pc,k,_,rhs,kept⟩ := once s slide 245 (s.sp+624) 249 x
    pos low room valid (by decide) (by omega) (setup245 slide s pos fp) src
  have lhs := image s.mem u.mem (slide+coefficientEntry) GuardConstants.coefficient
    (img.trans literals.1) (fun i a b => kept i (by omega) (by omega) (by omega))
  have setup := setup249 slide u pc (by rw [stk];exact (k 29 (by decide) (by decide)).trans fp) pages
  rw [stk] at setup
  obtain ⟨t,last,sp',pc',k',out,fixed⟩ := multiply u s.sp slide 249 5
    (s.sp+336) (slide+coefficientEntry) (s.sp+624) 254 GuardConstants.coefficient (sq x)
    pc low room valid (by decide) (by omega) (by omega) safe (by omega) setup lhs rhs
  refine ⟨t,by rw [run245,first,Option.bind_some,last],sp',pc',DeployCalls.kept k k',out,
    (fixed.readAt (by omega) (by omega)).trans rhs,?_⟩
  intro i h
  exact (fixed i (by omega) (by omega)).trans (kept i (by omega) (by omega) (by omega))

theorem at298 (slide : Nat) (s : CPU) (x y : Fp) (pos : s.pc = slide+strictEntry+4*298)
    (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fp : s.reg 29 = (s.sp+800).toUInt64)
    (a : read s.mem (s.sp+336) = some x) (b : read s.mem (s.sp+288) = some y) :
    ∃ t, run298 slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*302 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+624) = some (mul x y) ∧
      ∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+624) ∨ s.sp+664 ≤ i → t.mem i = s.mem i := by
  obtain ⟨t,done,sp',pc',k,out,fixed⟩ := multiply s s.sp slide 298 4 (s.sp+624)
    (s.sp+336) (s.sp+288) 302 x y pos low room valid (by decide) (by omega)
    (by omega) (by omega) (by omega) (setup298 slide s pos fp) a b
  exact ⟨t,done,sp',pc',k,out,fun i h => fixed i (by omega) (by omega)⟩

theorem at370 (slide : Nat) (s : CPU) (x : Fp) (pos : s.pc = slide+strictEntry+4*370)
    (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (a : read s.mem (s.sp+336) = some x) :
    ∃ t, run370 slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*374 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+336) = some (sq x) ∧
      read t.mem (s.sp+584) = some (sq x) ∧
      ∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+336) ∨
        (s.sp+376 ≤ i ∧ i < s.sp+584) ∨ s.sp+624 ≤ i → t.mem i = s.mem i := by
  obtain ⟨t,done,sp',pc',k,tmp,out,fixed⟩ := once s slide 370 (s.sp+584) 374 x
    pos low room valid (by decide) (by omega) (setup370 slide s pos fp) a
  exact ⟨t,done,sp',pc',k,tmp,out,fun i h => fixed i (by omega) (by omega) (by omega)⟩

theorem at400 (slide : Nat) (s : CPU) (a b c d : Fp)
    (pos : s.pc = slide+strictEntry+4*400)
    (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (pages : slide%4096 = 0)
    (safe : slide+slopeEntry+40 ≤ 2^64)
    (sep : slide+slopeEntry+40 ≤ s.sp-736 ∨ s.sp+816 ≤ slide+slopeEntry)
    (img : get s.mem (slide+slopeEntry) 40 = DeployWords.slope)
    (ha : read s.mem (s.sp+384) = some a) (hb : read s.mem (s.sp+424) = some b)
    (hc : read s.mem (s.sp+248) = some c) (hd : read s.mem (s.sp+624) = some d) :
    ∃ t, run400 slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*413 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+544) = some (mul a b) ∧
      read t.mem (s.sp+336) = some (mul GuardConstants.slope c) ∧
      read t.mem (s.sp+584) = some (mul (mul GuardConstants.slope c) d) ∧
      ∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+336) ∨
        (s.sp+376 ≤ i ∧ i < s.sp+544) ∨ s.sp+624 ≤ i → t.mem i = s.mem i := by
  obtain ⟨u,a1,sp1,pc1,k1,out1,f1⟩ := multiply s s.sp slide 400 4 (s.sp+544)
    (s.sp+384) (s.sp+424) 404 a b pos low room valid (by decide) (by omega)
    (by omega) (by omega) (by omega) (setup400 slide s pos fp) ha hb
  have lhs := image s.mem u.mem (slide+slopeEntry) GuardConstants.slope
    (img.trans literals.2) (fun i l h => f1 i (by omega) (by omega))
  have hc' := (f1.readAt (p := s.sp+248) (by omega) (by omega)).trans hc
  have setup2 := setup404 slide u pc1 pages
  rw [sp1] at setup2
  obtain ⟨v,a2,sp2,pc2,k2,out2,f2⟩ := multiply u s.sp slide 404 5 (s.sp+336)
    (slide+slopeEntry) (s.sp+248) 409 GuardConstants.slope c pc1 low room valid (by decide)
    (by omega) (by omega) safe (by omega) setup2 lhs hc'
  have k12 := DeployCalls.kept k1 k2
  have setup3 := setup409 slide v pc2 (by rw [sp2];exact (k12 29 (by decide) (by decide)).trans fp)
  rw [sp2] at setup3
  have hd' := (f2.readAt (p := s.sp+624) (by omega) (by omega)).trans
    ((f1.readAt (p := s.sp+624) (by omega) (by omega)).trans hd)
  obtain ⟨t,a3,sp3,pc3,k3,out3,f3⟩ := multiply v s.sp slide 409 4 (s.sp+584)
    (s.sp+336) (s.sp+624) 413 (mul GuardConstants.slope c) d pc2 low room valid (by decide)
    (by omega) (by omega) (by omega) (by omega) setup3 out2 hd'
  refine ⟨t,by rw [run400,a1,Option.bind_some,a2,Option.bind_some,a3],sp3,pc3,
    DeployCalls.kept k12 k3,?_,?_,out3,?_⟩
  · exact (f3.readAt (p := s.sp+544) (by omega) (by omega)).trans
      ((f2.readAt (p := s.sp+544) (by omega) (by omega)).trans out1)
  · exact (f3.readAt (p := s.sp+336) (by omega) (by omega)).trans out2
  · intro i h
    exact (f3 i (by omega) (by omega)).trans
      ((f2 i (by omega) (by omega)).trans (f1 i (by omega) (by omega)))

#print axioms literals
#print axioms image
#print axioms at245
#print axioms at298
#print axioms at370
#print axioms at400
end Fastpq.Security.DeployLiftCalls
