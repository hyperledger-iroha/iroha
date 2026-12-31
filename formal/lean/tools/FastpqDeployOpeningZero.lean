import FastpqDeployPacked
import FastpqDeployCompareBranches

/-! Two strict tests at words 88–103 and 104–119. The first serializer
writes the chosen stack operand to SP+624. The second reads a zero
literal from the image and writes SP+336. The two B.EQ sites share a
refusal target and have different continuations. -/
namespace Fastpq.Security.DeployOpeningZero
open GuardSave (CPU set)
open StrictField (Fp)
open GuardPowerSteps (Kept)
open WideStack (Stack get put)
open DeployWords (strictEntry zeroEntry toBytesEntry correctionEntry)
open DeployPackSites (args issue code pointers step)
open DeployStrictTail (pc)
open DeployPacked (call)
open GuardConstants (zero)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def Mapped (slide : Nat) (m : Stack) : Prop :=
  get m (slide+zeroEntry) 40 = DeployWords.zero

theorem literal : DeployWords.zero = GuardPre.bytes zero := rfl

theorem Mapped.read {slide m} (h : Mapped slide m) :
    GuardPre.read m (slide+zeroEntry) = some zero := by
  rw [GuardPre.read,h,literal,GuardPre.roundtrip]

def site (second : Bool) : DeployCompareBranches.Site := if second then .y else .delta
def start (second : Bool) : Nat := if second then 104 else 88
def offset (second : Bool) : Nat := if second then 88 else 168
def run (second : Bool) (slide : Nat) (s : CPU) :=
  ((call slide (start second) 3 s).bind (call slide (start second+3) 4)).bind
    (DeployCompareBranches.run (site second))

theorem sites (second : Bool) :
    code (start second) 3 = some [.call (.sub 0 176),.call (.add 1 (offset second)),
      .call (.bl (4*(if second then 0x471d else 0x472d)))] ∧
    code (start second+3) 4 = some [.adrp 1 50615,.add 1 1 1552,.call (.add 0 336),
      .call (.bl (4*(if second then 0x4719 else 0x4729)))] := by
  cases second <;> exact ⟨rfl,rfl⟩

theorem pages (second : Bool) (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide (start second+3)/4096+50615)*4096+1552 = slide+zeroEntry := by
  unfold pc strictEntry zeroEntry
  cases second <;> simp only [start,Bool.false_eq_true,↓reduceIte] <;> omega

theorem operand (second : Bool) (s : CPU) (slide : Nat) (pos : s.pc = pc slide (start second))
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    issue (start second) 3 s = some ⟨s.sp,slide+toBytesEntry,
      args s.reg (s.sp+624) (s.sp+offset second) (pc slide (start second+3)),s.mem⟩ := by
  rw [issue,(sites second).1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,GuardPowerFrame.subStep,pos,show (1:Nat) ≠ 31 by decide,↓reduceIte,
    fp,DeployStrictTail.sub (s.sp+624) 176,args,pc,strictEntry,toBytesEntry,Nat.add_assoc]
  cases second <;> rfl

theorem constant (second : Bool) (s : CPU) (sp slide : Nat)
    (pos : s.pc = pc slide (start second+3)) (stk : s.sp = sp) (aligned : slide%4096 = 0) :
    issue (start second+3) 4 s = some ⟨sp,slide+toBytesEntry,
      args s.reg (sp+336) (slide+zeroEntry) (pc slide (start second+7)),s.mem⟩ := by
  rw [issue,(sites second).2]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,stk,pos,show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 1 v 1 = v := rfl
  have v : ((pc slide (start second+3)/4096+50615)*4096).toUInt64 + (1552 : Nat).toUInt64 =
      (slide+zeroEntry).toUInt64 := by
    rw [← pages second slide aligned]
    exact (UInt64.ofNat_add _ _).symm
  rw [k,v,DeployPackSites.replace]
  simp only [args,pc,strictEntry,toBytesEntry,Nat.add_assoc]
  cases second <;> rfl

/-- Use the bounds of this image and these two arguments. No other
literal or lower allocation bound is needed by the serializer. -/
theorem serialize (s : CPU) (sp slide i n d p link : Nat) (x : Fp)
    (valid : slide+toBytesEntry+420 ≤ 2^64)
    (setup : issue i n s = some ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩)
    (src : p+40 ≤ 2^64) (dst : d+32 ≤ 2^64) (ret : link < 2^64)
    (raw : GuardPre.read s.mem p = some x) :
    ∃ t, call slide i n s = some t ∧ t.sp = sp ∧ t.pc = link ∧ Kept s.reg t.reg ∧
      t.mem = put s.mem d (GuardPack.run x) := by
  obtain ⟨a,b,c,kept⟩ := pointers s.reg d p link (by omega) (by omega) ret
  let entry : CPU := ⟨sp,slide+toBytesEntry,args s.reg d p link,s.mem⟩
  have dp : (entry.reg 0).toNat = d := a
  have pp : (entry.reg 1).toNat = p := b
  obtain ⟨t,halt,out⟩ := DeployPack.returned slide entry x rfl valid
    (by rw [pp];exact src) (by rw [dp];exact dst) (by rw [pp];exact raw)
  refine ⟨t,?_,out.sp,out.pc.trans c,?_,?_⟩
  · rw [call,setup,Option.bind_some];exact halt
  · exact fun j lo ne => (out.reg j lo).trans (kept j lo ne)
  · rw [out.mem,dp]

theorem compared (second : Bool) (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*(if second then 104 else 88))
    (room : s.sp+816 < 2^64) (pages : slide%4096 = 0)
    (safe : slide+correctionEntry+40 ≤ 2^64)
    (sep : slide+zeroEntry+40 ≤ s.sp-736 ∨ s.sp+1216 ≤ slide+zeroEntry)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (img : Mapped slide s.mem)
    (a : GuardPre.read s.mem (s.sp+(if second then 88 else 168)) = some x) :
    ∃ t, run second slide s = some t ∧ t.sp = s.sp ∧
      t.pc = slide+strictEntry+4*(if GuardCompare.run x zero then 492 else if second then 120 else 104) ∧
      Kept s.reg t.reg ∧ (∀ i, i < s.sp+336 ∨ s.sp+656 ≤ i → t.mem i = s.mem i) := by
  have bound : offset second ≤ 168 ∧ start second ≤ 104 := by cases second <;> decide
  have ranges : slide+toBytesEntry+420 ≤ 2^64 ∧ slide+zeroEntry+40 ≤ 2^64 ∧
      pc slide (start second+3) < 2^64 ∧ pc slide (start second+7) < 2^64 := by
    unfold correctionEntry at safe
    unfold pc strictEntry toBytesEntry zeroEntry
    omega
  obtain ⟨valid,literalBound,link1,link2⟩ := ranges
  obtain ⟨u,h1,stk1,pos1,k1,mem1⟩ := serialize s s.sp slide _ _ _ _ _ x valid
    (operand second s slide pos fp) (by omega) (by omega) link1 a
  have live : Mapped slide u.mem := by
    unfold Mapped
    rw [mem1,AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered x).1];omega)]
    exact img
  obtain ⟨v,h2,stk2,pos2,k2,mem2⟩ := serialize u s.sp slide _ _ _ _ _ zero valid
    (constant second u s.sp slide pos1 stk1 pages) literalBound (by omega) link2 live.read
  have firstBytes : get v.mem (s.sp+624) 32 = GuardPack.run x := by
    rw [mem2,AffineFrame.apart _ _ _ _ _ (by rw [(GuardPack.recovered zero).1];omega),mem1]
    exact AffineFrame.read _ _ _ _ (GuardPack.recovered x).1
  have secondBytes : get v.mem (s.sp+336) 32 = GuardPack.run zero := by
    rw [mem2]
    exact AffineFrame.read _ _ _ _ (GuardPack.recovered zero).1
  have k := DeployCalls.kept k1 k2
  have frame : (v.reg 29).toNat = s.sp+800 := by
    rw [k 29 (by decide) (by decide),fp]
    exact GuardPowerBytes.repr (by omega)
  obtain ⟨t,h3,pos3,stk3,mem3,k3⟩ :=
    DeployCompareBranches.compared (site second) v s.sp slide x zero
      (by rw [pos2];cases second <;> rfl) stk2
      (by rw [frame];cases second <;> rfl)
      (by cases second <;> exact firstBytes) (by cases second <;> exact secondBytes)
  refine ⟨t,?_,stk3,?_,?_,?_⟩
  · rw [run,h1,Option.bind_some,h2,Option.bind_some,h3]
  · rw [pos3]
    cases second <;> cases GuardCompare.run x zero <;> rfl
  · exact fun i ge ne => (k3 i (by omega)).trans (k i ge ne)
  · intro i out
    rw [mem3,mem2,mem1,WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered zero).1];omega),
      WideStack.outside _ _ _ _ (by rw [(GuardPack.recovered x).1];omega)]

#print axioms literal
#print axioms Mapped.read
#print axioms sites
#print axioms pages
#print axioms operand
#print axioms constant
#print axioms serialize
#print axioms compared
end Fastpq.Security.DeployOpeningZero
