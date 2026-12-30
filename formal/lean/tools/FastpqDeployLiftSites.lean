import FastpqDeployOpeningCurve
import FastpqDeployRootProduct

/-! Seven deployed call sites in the second half of strict.
FP points to SP+800. The two literal addresses use the page of the
ADRP instruction, including the page crossing within strict itself. -/
namespace Fastpq.Security.DeployLiftSites
open GuardSave (Bank CPU set)
open DeployWords (strictEntry productEntry squareNEntry coefficientEntry slopeEntry)
open DeployStrictTail (pc sub)
open DeployPackSites (issue code)
set_option maxRecDepth 16384
set_option maxHeartbeats 240000

structure Linked : Prop where
  a : DeployStrictTail.code 245 = some [.base (.sub 0 176),.base (.add 1 336),
    .movz 2 1,.base (.bl (4*0x462e))]
  b : code 249 5 = some [.adrp 0 50614,.add 0 0 2520,.call (.add 8 336),
    .call (.sub 1 176),.call (.bl (4*0x9108))]
  c : code 298 4 = some [.call (.sub 8 176),.call (.add 0 336),.call (.add 1 288),
    .call (.bl (4*0x90d8))]
  d : DeployStrictTail.code 370 = some [.base (.sub 0 216),.base (.add 1 336),
    .movz 2 1,.base (.bl (4*0x45b1))]
  e : code 400 4 = some [.call (.sub 8 256),.call (.add 0 384),.call (.add 1 424),
    .call (.bl (4*0x9072))]
  f : code 404 5 = some [.adrp 0 50614,.add 0 0 2360,.call (.add 8 336),
    .call (.add 1 248),.call (.bl (4*0x906d))]
  g : code 409 4 = some [.call (.sub 8 216),.call (.add 0 336),.call (.sub 1 176),
    .call (.bl (4*0x9069))]

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

def square (r : Bank) (d p link : Nat) :=
  set (set (set (set r 0 d.toUInt64) 1 p.toUInt64) 2 1) 30 link.toUInt64

def product (r : Bank) (d p q link : Nat) :=
  set (set (set (set r 8 d.toUInt64) 0 p.toUInt64) 1 q.toUInt64) 30 link.toUInt64

theorem pages (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide 249/4096+50614)*4096+2520 = slide+coefficientEntry ∧
    (pc slide 404/4096+50614)*4096+2360 = slide+slopeEntry := by
  unfold pc strictEntry coefficientEntry slopeEntry
  omega

private theorem combine (a b dst : Nat) (h : a+b = dst) :
    a.toUInt64 + b.toUInt64 = dst.toUInt64 := by
  rw [← h]
  exact (UInt64.ofNat_add _ _).symm

private theorem replaced (r : Bank) (a b d q l : UInt64) :
    set (set (set (set (set r 0 a) 0 b) 8 d) 1 q) 30 l =
      set (set (set (set r 8 d) 0 b) 1 q) 30 l := by
  funext i
  simp only [GuardSave.set]
  split <;> first | rfl | split <;> first | rfl | split <;> first | rfl | split <;> first | rfl | omega

theorem setup245 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 245)
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    DeployStrictTail.issue s 245 = some ⟨s.sp,slide+squareNEntry,
      square s.reg (s.sp+624) (s.sp+336) (pc slide 249),s.mem⟩ := by
  rw [DeployStrictTail.issue,sites.a]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployStrictTail.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,fp,
    show (1:Nat) ≠ 31 by decide,↓reduceIte]
  rw [sub (s.sp+624) 176]
  rfl

theorem setup249 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 249)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (aligned : slide%4096 = 0) :
    issue 249 5 s = some ⟨s.sp,slide+productEntry,
      product s.reg (s.sp+336) (slide+coefficientEntry) (s.sp+624) (pc slide 254),s.mem⟩ := by
  rw [issue,sites.b]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployPackSites.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,
    show (8:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 0 v 0 = v := rfl
  have f (u v w) : set (set (set s.reg 0 u) 0 v) 8 w 29 = (s.sp+800).toUInt64 := fp
  rw [k,combine _ _ _ (pages slide aligned).1,f,sub (s.sp+624) 176,replaced]
  rfl

theorem setup298 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 298)
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    issue 298 4 s = some ⟨s.sp,slide+productEntry,
      product s.reg (s.sp+624) (s.sp+336) (s.sp+288) (pc slide 302),s.mem⟩ := by
  rw [issue,sites.c]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployPackSites.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,fp,
    show (0:Nat) ≠ 31 by decide,show (1:Nat) ≠ 31 by decide,↓reduceIte]
  rw [sub (s.sp+624) 176]
  rfl

theorem setup370 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 370)
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    DeployStrictTail.issue s 370 = some ⟨s.sp,slide+squareNEntry,
      square s.reg (s.sp+584) (s.sp+336) (pc slide 374),s.mem⟩ := by
  rw [DeployStrictTail.issue,sites.d]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployStrictTail.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,fp,
    show (1:Nat) ≠ 31 by decide,↓reduceIte]
  rw [sub (s.sp+584) 216]
  rfl

theorem setup400 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 400)
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    issue 400 4 s = some ⟨s.sp,slide+productEntry,
      product s.reg (s.sp+544) (s.sp+384) (s.sp+424) (pc slide 404),s.mem⟩ := by
  rw [issue,sites.e]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployPackSites.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,fp,
    show (0:Nat) ≠ 31 by decide,show (1:Nat) ≠ 31 by decide,↓reduceIte]
  rw [sub (s.sp+544) 256]
  rfl

theorem setup404 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 404)
    (aligned : slide%4096 = 0) :
    issue 404 5 s = some ⟨s.sp,slide+productEntry,
      product s.reg (s.sp+336) (slide+slopeEntry) (s.sp+248) (pc slide 409),s.mem⟩ := by
  rw [issue,sites.f]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployPackSites.step,
    GuardPowerCaller.step,GuardSave.step,pos,show (1:Nat) ≠ 31 by decide,
    show (8:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 0 v 0 = v := rfl
  rw [k,combine _ _ _ (pages slide aligned).2,replaced]
  rfl

theorem setup409 (slide : Nat) (s : CPU) (pos : s.pc = pc slide 409)
    (fp : s.reg 29 = (s.sp+800).toUInt64) :
    issue 409 4 s = some ⟨s.sp,slide+productEntry,
      product s.reg (s.sp+584) (s.sp+336) (s.sp+624) (pc slide 413),s.mem⟩ := by
  rw [issue,sites.g]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployPackSites.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,pos,fp,
    show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have f (u v) : set (set s.reg 8 u) 0 v 29 = (s.sp+800).toUInt64 := fp
  rw [f,sub (s.sp+584) 216,sub (s.sp+624) 176]
  rfl

#print axioms sites
#print axioms pages
#print axioms combine
#print axioms replaced
#print axioms setup245
#print axioms setup249
#print axioms setup298
#print axioms setup370
#print axioms setup400
#print axioms setup404
#print axioms setup409
end Fastpq.Security.DeployLiftSites
