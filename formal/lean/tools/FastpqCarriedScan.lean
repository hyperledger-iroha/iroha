import FastpqAuthorityAdmission

/-! LDRB and conditional branches in the Ed25519 key structure check.
The first 30 tests jump on a nonzero byte. Test 30 jumps to the last
load on zero and falls through to success on nonzero. -/
namespace Fastpq.Security.CarriedNative.Scan
open WideStack (Stack get)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
open DeployFile (instructions)
open GuardSave (CPU set)
set_option maxRecDepth 24000
set_option maxHeartbeats 1600000

def head : List Nat :=
  [0xd0062960,0x91001400,0xf100805f,0x54000841]
def chain : List Nat :=
  [0x39400268,0x350007a8,0x39400668,0x35000768,0x39400a68,0x35000728,0x39400e68,
   0x350006e8,0x39401268,0x350006a8,0x39401668,0x35000668,0x39401a68,0x35000628,
   0x39401e68,0x350005e8,0x39402268,0x350005a8,0x39402668,0x35000568,0x39402a68,
   0x35000528,0x39402e68,0x350004e8,0x39403268,0x350004a8,0x39403668,0x35000468,
   0x39403a68,0x35000428,0x39403e68,0x350003e8,0x39404268,0x350003a8,0x39404668,
   0x35000368,0x39404a68,0x35000328,0x39404e68,0x350002e8,0x39405268,0x350002a8,
   0x39405668,0x35000268,0x39405a68,0x35000228,0x39405e68,0x350001e8,0x39406268,
   0x350001a8,0x39406668,0x35000168,0x39406a68,0x35000128,0x39406e68,0x350000e8,
   0x39407268,0x350000a8,0x39407668,0x35000068,0x39407a68,0x34000ee8]
def yes : List Nat :=
  [0xd2800000,0x528004c1,0x14000070]
def short : List Nat :=
  [0x528004c1,0x1400006e]
def last : List Nat :=
  [0x39407e68,0x7100011f,0x9a9f0000,0x528004c1,0x17fffff8]

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x107d7ea70 head &&
    contents disk 0x107d7ea80 chain && contents disk 0x107d7eb78 yes &&
    contents disk 0x107d7eb84 short && contents disk 0x107d7ed50 last

structure Code (m : Stack) (s : Nat) : Prop where
  start : instructions m s (s+0x107d7ea70) 4 = some head
  bytes : instructions m s (s+0x107d7ea80) 62 = some chain
  good : instructions m s (s+0x107d7eb78) 3 = some yes
  bad : instructions m s (s+0x107d7eb84) 2 = some short
  tail : instructions m s (s+0x107d7ed50) 5 = some last

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    Code m s := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

structure Pair where
  off : Nat
  nz : Bool
  jump : Nat
  deriving DecidableEq, Repr

def decode : List Nat → Option (List Pair)
  | [] => some []
  | w :: b :: rest =>
    if w/2^22 = 0xe5 ∧ w%1024 = 19*32+8 ∧ b%32 = 8 ∧
        (b/2^24 = 0x35 ∨ b/2^24 = 0x34) ∧ b/32%524288 < 2^18 then
      (decode rest).map (⟨w/1024%4096,b/2^24 == 0x35,b/32%524288*4⟩ :: ·)
    else none
  | _ => none

def plan (i : Nat) : Pair := if i = 30 then ⟨30,false,476⟩ else ⟨i,true,244-8*i⟩

def pattern := (List.range' 0 30).map plan ++ [plan 30]

theorem decoded : decode chain = some pattern := by decide +kernel

def walk (r : Nat → UInt8) (pc : Nat) (w8 : UInt8) : List Pair → Nat × UInt8
  | [] => (pc,w8)
  | t :: ts =>
    let byte := r t.off
    if (byte != 0) = t.nz then (pc+4+t.jump,byte)
    else walk r (pc+8) byte ts

def Hit (r : Nat → UInt8) (i n : Nat) := ∃ j, i ≤ j ∧ j < n ∧ r j ≠ 0

open Classical in
theorem walked (r : Nat → UInt8) (s i n : Nat) (w8 : UInt8) (bound : i+n = 30) :
    (walk r (s+0x107d7ea80+8*i) w8 ((List.range' i n).map plan ++ [plan 30])).1 =
      if Hit r i 31 then s+0x107d7eb78 else s+0x107d7ed50 := by
  induction n generalizing i w8 with
  | zero =>
    have : i = 30 := by omega
    subst i
    have hit : Hit r 30 31 ↔ r 30 ≠ 0 :=
      ⟨fun ⟨j,l,u,h⟩ => (show j = 30 by omega) ▸ h,fun h => ⟨30,by decide,by decide,h⟩⟩
    by_cases z : r 30 = 0 <;> simp [walk,plan,hit,z] <;> omega
  | succ n ih =>
    have ne : i ≠ 30 := by omega
    have pl : plan i = ⟨i,true,244-8*i⟩ := by simp [plan,ne]
    rw [List.range'_succ,List.map_cons,List.cons_append,pl,walk]
    by_cases z : r i = 0
    · have more : Hit r i 31 ↔ Hit r (i+1) 31 := by
        constructor
        · rintro ⟨j,l,u,h⟩
          have : j ≠ i := fun e => h (e.symm ▸ z)
          exact ⟨j,by omega,u,h⟩
        · rintro ⟨j,l,u,h⟩
          exact ⟨j,by omega,u,h⟩
      simp [z,more]
      rw [show s+0x107d7ea80+8*i+8 = s+0x107d7ea80+8*(i+1) by omega]
      exact ih (i+1) 0 (by omega)
    · have hit : Hit r i 31 := ⟨i,Nat.le_refl _,by omega,z⟩
      simp [z,hit]
      omega

#print axioms fetched
#print axioms decoded
#print axioms walked
end Fastpq.Security.CarriedNative.Scan
