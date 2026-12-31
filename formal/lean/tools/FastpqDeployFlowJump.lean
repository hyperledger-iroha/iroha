import FastpqDeployFileSession

/-! Branches inside the two diagnostic paths. Read the word at the slid PC,
sign-extend its word displacement and compute the next PC modulo 2^64.
The comparison uses the low 32 bits of the encoded register for CBZ Wt
and the zero flag from the preceding instruction for B.NE. -/
namespace Fastpq.Security.DeployFlow
open DeployDalekMachine (State half size sext)
open DeployDalekGraph (Fn entry code)
open DeployFile (Ready fetch listed)
open WideStack (Stack)
set_option maxRecDepth 18000
set_option maxHeartbeats 600000

def addr (slide : Nat) (f : Fn) (i : Nat) := slide+entry f+4*i

def branch (pc w : Nat) (s : State) : Option Nat :=
  let cond := (pc + 4*sext (w/32%2^19) 19)%size
  let fall := (pc+4)%size
  if w/2^24 = 0x34 then some (if s.x (w%32)%half = 0 then cond else fall)
  else if w/2^24 = 0x54 ∧ w%32 = 1 then some (if s.z = true then fall else cond)
  else if w/2^26 = 5 then some ((pc + 4*sext (w%2^26) 26)%size)
  else none

def jump (m : Stack) (slide pc : Nat) (s : State) : Option Nat :=
  (fetch m slide pc).bind fun w => branch pc w s

variable {disk m : Stack} {slide : Nat}

theorem fetched (h : Ready disk slide m) (f : Fn) (i : Nat) (hi : i < (code f).length) :
    fetch m slide (addr slide f i) = some (code f)[i] :=
  h.executable _ _ (listed f) i hi

theorem fits (h : Ready disk slide m) (f : Fn) (i : Nat) (hi : i < (code f).length) :
    addr slide f i + 4 ≤ 2^64 := by
  have read := fetched h f i hi
  unfold fetch at read
  split at read
  · exact ‹_ ∧ _ ∧ _ ∧ _ ∧ _›.2.2.2.2
  · contradiction

theorem cbz (h : Ready disk slide m) (s : State) :
    jump m slide (addr slide .decompress 11) s =
      some (if s.x 8 % half = 0 then addr slide .decompress 76 else addr slide .decompress 12) := by
  have hi := fits h .decompress 76 (by decide)
  rw [jump,fetched h .decompress 11 (by decide)]
  let pc := addr slide .decompress 11
  change some (if s.x 8%half = 0 then (pc+4*65)%2^64 else (pc+4)%2^64) = _
  dsimp only [pc,addr] at *
  simp only [Option.some.injEq]; split <;> omega

theorem skip (h : Ready disk slide m) (s : State) :
    jump m slide (addr slide .decompress 75) s = some (addr slide .decompress 77) := by
  have hi := fits h .decompress 77 (by decide)
  rw [jump,fetched h .decompress 75 (by decide)]
  change some ((addr slide .decompress 75 + 4*2)%2^64) = _
  dsimp only [addr] at *
  simp only [Option.some.injEq]
  omega

theorem again (h : Ready disk slide m) (s : State) :
    jump m slide (addr slide .powLast 84) s =
      some (if s.z = true then addr slide .powLast 85 else addr slide .powLast 5) := by
  have hi := fits h .powLast 85 (by decide)
  rw [jump,fetched h .powLast 84 (by decide)]
  let pc := addr slide .powLast 84
  change some (if s.z = true then (pc+4)%2^64 else (pc+4*sext 524209 19)%2^64) = _
  rw [show sext 524209 19 = 2^64-79 by decide]
  dsimp only [pc,addr] at *
  simp only [Option.some.injEq]; split <;> omega

#print axioms fetched
#print axioms fits
#print axioms cbz
#print axioms skip
#print axioms again
end Fastpq.Security.DeployFlow
