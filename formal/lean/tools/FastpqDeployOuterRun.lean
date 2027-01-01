import FastpqDeployOuterCode

/-! Follow the byte write to RET or the cleanup BL. The five reloads
use the actual saved bytes at this point. The BL case ends at its
destination with the link and argument set. -/
namespace Fastpq.Security.DeployFlow.Outer
open GuardSave (CPU Bank set)
open WideStack (Stack put get)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployService (Locations)
open ReturnSave (load)
set_option maxHeartbeats 1050000
set_option maxRecDepth 25000

def run (s : Nat) (z : CPU) : Option CPU := do
  let b ← store s z
  let (zero,a) ← route s b
  let ws ← instructions a.mem s a.pc (if zero then 7 else 2)
  GuardSave.run a ws

structure Room (s : Nat) (z : CPU) : Prop where
  fits : z.sp+368 < 2^64
  away : (z.reg 19).toNat < s+0x100000000 ∨ s+0x118d08000 ≤ (z.reg 19).toNat
  slot : (z.reg 19).toNat < z.sp+160 ∨ z.sp+192 ≤ (z.reg 19).toNat
  saved : (z.reg 19).toNat < z.sp+288 ∨ z.sp+368 ≤ (z.reg 19).toNat

def reload (m : Stack) (p : Nat) (r : Bank) : Bank :=
  let r := DeployConsumerFrame.pair r 29 30 (load m (p+352))
  let r := DeployConsumerFrame.pair r 20 19 (load m (p+336))
  let r := DeployConsumerFrame.pair r 22 21 (load m (p+320))
  let r := DeployConsumerFrame.pair r 24 23 (load m (p+304))
  DeployConsumerFrame.pair r 28 27 (load m (p+288))

structure Outcome (s : Nat) (z out : CPU) : Prop where
  byte : out.mem (z.reg 19).toNat = 255
  outside : ∀ i, i ≠ (z.reg 19).toNat → out.mem i = z.mem i
  slot : get out.mem (z.sp+160) 32 = get z.mem (z.sp+160) 32
  value : out.reg 8 = 255
  returned : z.reg 23 = 0 → out.sp = z.sp+368 ∧ out.sp < 2^64 ∧
    out.pc = (ChallengeStack.word z.mem (z.sp+360)).toNat ∧
    out.reg = reload z.mem z.sp (set z.reg 8 255)
  cleanup : z.reg 23 ≠ 0 → out.sp = z.sp ∧ out.pc = s+0x107c12070 ∧
    out.reg 0 = z.reg 21 ∧ (out.reg 30).toNat = s+0x10199645c ∧
    out.reg = set (set (set z.reg 8 255) 0 (z.reg 21)) 30 (s+0x10199645c).toUInt64

variable {s cache h : Nat} {disk : Stack} {z : CPU}

private theorem outside (z : CPU) (i : Nat) (ne : i ≠ (z.reg 19).toNat) :
    (written z).mem i = z.mem i :=
  WideStack.outside _ _ [_] i (by simp only [List.length_cons,List.length_nil]; omega)

private theorem apart (z : CPU) (p n : Nat)
    (sep : (z.reg 19).toNat < p ∨ p+n ≤ (z.reg 19).toNat) :
    get (written z).mem p n = get z.mem p n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact outside _ _ (by omega)

theorem stamped (room : Room s z) (img : Image disk z.mem h s) :
    Image disk (written z).mem h s := by
  have := room.away
  exact ⟨img.accepted,img.layout,img.text.afterReturn (fun i lo hi => outside _ _ (by omega))⟩

private theorem reloaded (room : Room s z) (r : Bank) :
    reload (written z).mem z.sp r = reload z.mem z.sp r := by
  have := room.saved
  simp (disch := omega) only [reload,load,ChallengeStack.word,apart]

private theorem restored (room : Room s z) (pc : Nat) :
    GuardSave.run {(written z) with pc} exitCode =
      some ⟨z.sp+368,(ChallengeStack.word z.mem (z.sp+360)).toNat,
        reload z.mem z.sp (set z.reg 8 255),(written z).mem⟩ := by
  rw [GuardSave.run,decoded.2,Option.map_some]
  rw [← reloaded room]
  have := room.saved
  rw [ChallengeStack.word,← apart z (z.sp+360) 8 (by omega)]
  rfl

private theorem invoke (s : Nat) (z : CPU) :
    GuardSave.run {(written z) with pc := s+0x101996454} callCode =
      some ⟨z.sp,s+0x107c12070,
        set (set (set z.reg 8 255) 0 (z.reg 21)) 30 (s+0x10199645c).toUInt64,(written z).mem⟩ := by
  rw [GuardSave.run,decoded.1,Option.map_some]
  change some (CPU.mk z.sp (s+0x101996454+4+0x627bc18)
    (set (set (set z.reg 8 255) 0 (z.reg 21)) 30 (s+0x101996454+4+4).toUInt64)
    (written z).mem) = _
  simp only [Nat.add_assoc,Nat.reduceAdd]

theorem completed (ok : check disk = true) (l : Locations s cache)
    (img : Image disk z.mem h s) (pos : z.pc = s+entry) (room : Room s z) :
    ∃ out, run s z = some out ∧ Outcome s z out := by
  have im := stamped room img
  have byte : (written z).mem (z.reg 19).toNat = 255 := by
    simp [written,put]
  have start : (written z).pc = s+0x101996450 := by
    change z.pc+8 = _
    rw [pos]
    rfl
  have test := route_eq ok im start
  have dest := fetched ok im
  have old := apart z (z.sp+160) 32 room.slot
  have same : (written z).reg 23 = z.reg 23 := rfl
  unfold run
  rw [store_eq ok img pos]
  simp only [Option.bind_eq_bind,Option.bind_some,test,same]
  by_cases zero : z.reg 23 = 0
  · simp only [zero,decide_true,↓reduceIte,dest.2.2.2,Option.bind_some]
    exact ⟨_,restored room _,byte,outside z,old,rfl,
      fun _ => ⟨rfl,room.fits,rfl,rfl⟩,fun ne => (ne zero).elim⟩
  · have fit : s+0x118d08000 ≤ 2^64 := l.fit
    have link := GuardPowerBytes.repr (n:=s+0x10199645c) (by omega)
    simp only [zero,decide_false,Bool.false_eq_true,↓reduceIte,dest.2.2.1,Option.bind_some]
    exact ⟨_,invoke s z,byte,outside z,old,rfl,fun eq => (zero eq).elim,
      fun _ => ⟨rfl,rfl,rfl,link,rfl⟩⟩

#print axioms stamped
#print axioms completed
end Fastpq.Security.DeployFlow.Outer
