import FastpqDeployPackSites
import FastpqDeployPack

/-! The product and the constant one are packed into disjoint buffers
in the same memory. The second call must see the literal after the
first store and preserve the first result. -/
namespace Fastpq.Security.DeployPacked
open GuardSave (CPU)
open StrictField (Fp)
open DeployWords (unitEntry toBytesEntry)
open GuardPowerSteps (Kept)
open WideStack (Stack get put)
open DeployPackSites (Layout Mapped issue args pointers)
open DeployStrictTail (pc)
set_option maxRecDepth 16384
set_option maxHeartbeats 200000

def call (slide i n : Nat) (s : CPU) := (issue i n s).bind (DeployPack.run slide)
def run (slide : Nat) (s : CPU) := (call slide 475 3 s).bind (call slide 478 4)

def saved (m : Stack) (sp : Nat) (x : Fp) :=
  put (put m (sp+672) (GuardPack.run x)) (sp+336) (GuardPack.run GuardConstants.unit)

theorem serialize (s : CPU) (sp slide i n d p link : Nat) (x : Fp)
    (h : Layout sp slide)
    (setup : issue i n s = some ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩)
    (src : p+40 ≤ 2^64) (dst : d+32 ≤ 2^64) (ret : link < 2^64)
    (operand : GuardPre.read s.mem p = some x) :
    ∃ t, call slide i n s = some t ∧ t.sp = sp ∧ t.pc = link ∧ Kept s.reg t.reg ∧
      t.mem = put s.mem d (GuardPack.run x) := by
  obtain ⟨a,b,c,kept⟩ := pointers s.reg d p link (by omega) (by omega) ret
  let entry : CPU := ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩
  have dp : (entry.reg 0).toNat = d := a
  have pp : (entry.reg 1).toNat = p := b
  obtain ⟨t,halt,out⟩ := DeployPack.returned slide entry x rfl h.code.2.1
    (by rw [pp];exact src) (by rw [dp];exact dst)
    (by rw [pp];exact operand)
  refine ⟨t,?_,out.sp,out.pc.trans c,?_,?_⟩
  · rw [call,setup,Option.bind_some];exact halt
  · exact fun j lo ne => (out.reg j lo).trans (kept j lo ne)
  · rw [out.mem,dp]

theorem both (s : CPU) (sp slide : Nat) (x : Fp) (h : Layout sp slide)
    (pos : s.pc = pc slide 475) (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64)
    (operand : GuardPre.read s.mem (sp+584) = some x) (mapped : Mapped slide s.mem) :
    ∃ t, run slide s = some t ∧ t.sp = sp ∧ t.pc = pc slide 482 ∧ Kept s.reg t.reg ∧
      t.mem = saved s.mem sp x := by
  have room := h.room
  have code := h.code.2.2
  have link1 : pc slide 478 < 2^64 := by unfold pc at *;omega
  have link2 : pc slide 482 < 2^64 := by unfold pc at *;omega
  obtain ⟨u,first,stk1,pos1,k,mem⟩ := serialize s sp slide 475 3 _ _ _ x h
    (DeployPackSites.first s sp slide stk pos fp) (by omega) (by omega) link1 operand
  have lit : Mapped slide u.mem := by
    apply mapped.preserved h
    intro i outside
    rw [mem]
    apply WideStack.outside
    rw [(GuardPack.recovered x).1]
    omega
  obtain ⟨t,second,stk2,pos2,k2,mem2⟩ := serialize u sp slide 478 4 _ _ _ GuardConstants.unit h
    (DeployPackSites.second u sp slide stk1 pos1 h.aligned) h.valid (by omega) link2 lit.read
  refine ⟨t,by rw [run,first,Option.bind_some,second],stk2,pos2,DeployCalls.kept k k2,?_⟩
  rw [mem2,mem,saved]

theorem buffers (m : Stack) (sp : Nat) (x : Fp) :
    get (saved m sp x) (sp+672) 32 = GuardPack.run x ∧
    get (saved m sp x) (sp+336) 32 = GuardPack.run GuardConstants.unit := by
  unfold saved
  constructor
  · rw [AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered _).1];omega)]
    exact AffineFrame.read _ _ _ _ (GuardPack.recovered x).1
  · exact AffineFrame.read _ _ _ _ (GuardPack.recovered _).1

theorem outside (m : Stack) (sp : Nat) (x : Fp) (i : Nat)
    (hi : i < sp+336 ∨ sp+368 ≤ i) (hj : i < sp+672 ∨ sp+704 ≤ i) :
    saved m sp x i = m i := by
  rw [saved,WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered _).1];exact hi),
    WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered _).1];exact hj)]

#print axioms serialize
#print axioms both
#print axioms buffers
#print axioms outside
end Fastpq.Security.DeployPacked
