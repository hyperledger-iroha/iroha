import FastpqDeployAdmissionCode

/-! The general dispatcher uses a 528-byte frame. Run the actual four
argument moves, BL, and the status test at its return address. MOV X8,X27
between BICS and B.EQ preserves the zero flag. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployFile (fetch instructions)
open DeployConsumer (Image moveArgs link simple branchEq)
open DeployMach (fileSize)
set_option maxRecDepth 30000
set_option maxHeartbeats 1250000

variable {disk : Stack} {a : CPU} {h s : Nat}

def moves (s : Nat) (a : CPU) : CPU :=
  {a with pc := pc s 867
          reg := set (set (set (set a.reg 0 (a.sp+16).toUInt64) 1 (a.reg 22)) 2 (a.reg 25)) 3 (a.reg 24)}

def target (s : Nat) (a : CPU) : CPU :=
  {moves s a with pc := s+DeployReloc.entry
                  reg := set (moves s a).reg 30 (pc s 868).toUInt64}

/-- Extract the nine-word window once before decoding individual instructions. -/
def window : List Nat := [0x910043e0,0xaa1603e1,0xaa1903e2,0xaa1803e3,0x961143b7,
  0x52801fe8,0x6a20011f,0xaa1b03e8,0x540000c0]

theorem window_eq : (words.drop 863).take 9 = window := by decide +kernel

theorem index (j : Nat) (bound : j < 9) : words[863+j]! = window[j]! := by
  have cap : 863+j < words.length := by rw [facts.1]; omega
  have lim : j < ((words.drop 863).take 9).length := by
    rw [List.length_take,List.length_drop,facts.1]; omega
  rw [← window_eq,getElem!_pos ((words.drop 863).take 9) j lim,List.getElem_take,List.getElem_drop,
    getElem!_pos words (863+j) cap]

theorem window_fetch (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (j : Nat) (bound : j < 9) :
    fetch a.mem s (pc s (863+j)) = some window[j]! :=
  (word img ok (863+j) (by omega)).trans (congrArg some (index j bound))

theorem branchWord (img : Image disk a.mem h s) (ok : check fileSize disk = true) :
    fetch a.mem s (pc s 867) = some 0x961143b7 :=
  window_fetch img ok 4 (by decide)

theorem destination (s : Nat) :
    GuardControl.target (pc s 867) 0x961143b7 = s+DeployReloc.entry := by
  rw [show pc s 867 = s+(entry+4*867) by unfold pc; omega,
      GuardControl.shifted s _ _ (by decide)]
  rfl

theorem sent (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 863) :
    DeployConsumer.send s a = some (target s a) := by
  have sites : ((words.drop 863).take 4).mapM GuardSave.decode =
      some [.addSP 0 16,.mov 1 22,.mov 2 25,.mov 3 24] := by
    rw [← show min (4 : Nat) 9 = 4 from rfl,← List.take_take,window_eq]; rfl
  have args : moveArgs s a = some (moves s a) := by
    rw [moveArgs,pos,block img ok 863 4 (by decide),Option.bind_some,GuardSave.run,sites,Option.map_some]
    change some (α:=CPU) {moves s a with pc := a.pc+16} = _
    rw [pos]; rfl
  have f : fetch (moves s a).mem s (moves s a).pc = some 0x961143b7 :=
    branchWord img ok
  rw [DeployConsumer.send,args,Option.bind_some,link,f,Option.bind_some,
      DeployStrictExit.selected (show (0x961143b7 : Nat)/2^26 = 37 by decide),
      show (moves s a).pc = pc s 867 from rfl,destination]
  rfl

theorem back (img : Image disk a.mem h s) :
    ((target s a).reg 30).toNat = pc s 868 := by
  change (pc s 868).toUInt64.toNat = _
  rw [Nat.toUInt64,UInt64.toNat_ofNat']
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  exact Nat.mod_eq_of_lt (by unfold pc entry; omega)

/-- Carry the flag through a decoded, flag-preserving register move. -/
def restore (s : Nat) (x : CPU × Bool) : Option (CPU × Bool) :=
  (fetch x.1.mem s x.1.pc).bind fun w =>
    match GuardSave.decode w with
    | some (.mov d src) =>
      some ({x.1 with pc := x.1.pc+4, reg := set x.1.reg d (x.1.reg src)},x.2)
    | _ => none

def decideReturn (s : Nat) (a : CPU) : Option CPU :=
  (((simple s a).bind (DeployConsumerLowByte.bics s)).bind (restore s)).bind (branchEq s)

def decided (s : Nat) (a : CPU) : CPU :=
  {a with pc := pc s (if (a.reg 0).toNat%256 = 255 then 877 else 872)
          reg := set (set a.reg 8 255) 8 (a.reg 27)}

theorem decided_eq (img : Image disk a.mem h s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 868) : decideReturn s a = some (decided s a) := by
  let t := {a with pc := pc s 869,reg := set a.reg 8 255}
  let u := {t with pc := pc s 870}
  let v := {u with pc := pc s 871,reg := set t.reg 8 (a.reg 27)}
  have mov : simple s a = some t := by
    have first : fetch a.mem s a.pc = some 0x52801fe8 := by
      rw [pos]; exact window_fetch img ok 5 (by decide)
    rw [simple,DeployPhysicalExit.step,first]
    change some (α:=CPU) {a with pc := a.pc+4,reg := set a.reg 8 255} = _
    rw [pos]; rfl
  have flags : DeployConsumerLowByte.bics s t = some (u,decide ((a.reg 0).toNat%256 = 255)) := by
    have second : fetch t.mem s t.pc = some 0x6a20011f := window_fetch img ok 6 (by decide)
    rw [DeployConsumerLowByte.bics,second]
    change some (u,decide (((255 : UInt32) &&& ~~~(a.reg 0).toUInt32) = 0)) = _
    simp only [DeployConsumerLowByte.lowByte]
  have keep (z : Bool) : restore s (u,z) = some (v,z) := by
    have third : fetch u.mem s u.pc = some 0xaa1b03e8 := window_fetch img ok 7 (by decide)
    simp only [restore,third]; rfl
  have last : fetch v.mem s v.pc = some 0x540000c0 := window_fetch img ok 8 (by decide)
  rw [decideReturn,mov,Option.bind_some,flags,Option.bind_some,keep,Option.bind_some,
    branchEq]
  simp only [last]
  by_cases hz : (a.reg 0).toNat%256 = 255 <;> simp only [decided,hz,↓reduceIte,decide_true,
    decide_false] <;> rfl

#print axioms window_eq
#print axioms index
#print axioms window_fetch
#print axioms branchWord
#print axioms destination
#print axioms sent
#print axioms back
#print axioms decided_eq
end Fastpq.Security.DeployAdmission
