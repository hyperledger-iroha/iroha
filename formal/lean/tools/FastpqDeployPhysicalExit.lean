import FastpqDeployFlowBound

/-! Follow the diagnostic returns to the entry of the shared
epilogue. Only the inspection path needs a flag. CMP compares
the low word of X0, MOVZ preserves Z and CSINC selects X8 or X8+1.
The branch operands and status constants come from the fetched words. -/
namespace Fastpq.Security.DeployPhysicalExit
open DeployFile (Ready fetch)
open DeployMapped (Placement)
open DeployWords (validate validateEntry)
open DeployDiagnosticBody (pc done imm)
open DeployDalekCaller (smallCode)
open GuardSave (CPU set)
open WideStack (Stack)
set_option maxRecDepth 16000
set_option maxHeartbeats 330000

structure Cursor where
  cpu : CPU
  zero : Option Bool

/-- Restrict MOVZ to its low-halfword W form and B to the forward
displacements used by the three returns. CSINC requires a prior CMP. -/
def applyWord (w : Nat) (s : Cursor) : Option Cursor :=
  let a := s.cpu
  let b := {a with pc := a.pc+4}
  if w = 0x7100001f then
    some ⟨b,some (decide ((a.reg 0).toUInt32 = 0))⟩
  else if w / 2^21 = 0x294 ∧ w%32 ≠ 31 then
    some ⟨{b with reg := set a.reg (w%32) (w/32%65536).toUInt64},s.zero⟩
  else if w = 0x9a881500 then
    s.zero.map fun z =>
      ⟨{b with reg := set a.reg 0 (if z then a.reg 8 + 1 else a.reg 8)},s.zero⟩
  else if w / 2^25 = 10 then
    some ⟨{a with pc := GuardControl.target a.pc w},s.zero⟩
  else none

def step (slide : Nat) (s : Cursor) : Option Cursor :=
  (fetch s.cpu.mem slide s.cpu.pc).bind fun w => applyWord w s

def stop (s : Cursor) : Option CPU := if s.cpu.pc < 2^64 then some s.cpu else none

def walk (slide : Nat) : Nat → Cursor → Option CPU
  | 0,s => if s.cpu.pc = pc slide 64 then stop s else none
  | n+1,s => if s.cpu.pc = pc slide 64 then stop s
    else (step slide s).bind (walk slide n)

def run (slide : Nat) (a : CPU) := walk slide 4 ⟨a,none⟩

variable {disk : Stack} {a : CPU} {sp slide : Nat}

theorem arrived (p : Placement sp slide) (pos : a.pc = pc slide 64)
    (n : Nat) (z : Option Bool) : walk slide n ⟨a,z⟩ = some a := by
  have bound : pc slide 64 < 2^64 := by have := p.fits; unfold pc validateEntry; omega
  cases n <;> simp only [walk,stop,pos,bound,↓reduceIte]

theorem advance (h : Ready disk slide a.mem)
    {i : Nat} (pos : a.pc = pc slide i) (lt : i < 64) {z : Option Bool} {t : Cursor}
    (exec : applyWord validate[i]! ⟨a,z⟩ = some t) (n : Nat) :
    walk slide (n+1) ⟨a,z⟩ = walk slide n t := by
  have hi : i < validate.length := by rw [show validate.length = 68 from rfl]; omega
  have ins : fetch a.mem slide a.pc = some validate[i]! := by
    rw [pos,getElem!_pos validate i hi]
    exact h.executable validateEntry validate (by decide) i hi
  have before : a.pc ≠ pc slide 64 := by rw [pos];unfold pc; omega
  simp only [walk,before,↓reduceIte,step,ins,Option.bind_some,exec]

theorem at55 (h : Ready disk slide a.mem) (p : Placement sp slide)
    (pos : a.pc = pc slide 55) :
    run slide a = some (done slide {a with reg := set a.reg 8 (imm 56)}
      (smallCode (a.reg 0).toUInt32)) := by
  let z := some (decide ((a.reg 0).toUInt32 = 0))
  let b : CPU := {a with pc := pc slide 56}
  let c : CPU := {b with pc := pc slide 57,reg := set b.reg 8 (imm 56)}
  let d : CPU := {c with pc := pc slide 58,reg := set c.reg 0 (smallCode (a.reg 0).toUInt32)}
  let e := done slide c (smallCode (a.reg 0).toUInt32)
  have cmp : applyWord validate[55]! ⟨a,none⟩ = some ⟨b,z⟩ := by
    change some (α:=Cursor) ⟨{a with pc := a.pc+4},z⟩ = _
    rw [pos]; rfl
  have mov : applyWord validate[56]! ⟨b,z⟩ = some ⟨c,z⟩ := rfl
  have inc : applyWord validate[57]! ⟨c,z⟩ = some ⟨d,z⟩ := by
    let x := if decide ((a.reg 0).toUInt32 = 0) then imm 56 + 1 else imm 56
    have status : x = smallCode (a.reg 0).toUInt32 := by simp only [x,smallCode,decide_eq_true_eq]
    change some (α:=Cursor) ⟨{c with pc := c.pc+4,reg := set c.reg 0 x},z⟩ = _
    rw [status]; rfl
  have branch : applyWord validate[58]! ⟨d,z⟩ = some ⟨e,z⟩ := rfl
  rw [run,advance h pos (by decide) cmp,
    advance (a:=b) h (i:=56) rfl (by decide) mov,
    advance (a:=c) h (i:=57) rfl (by decide) inc,
    advance (a:=d) h (i:=58) rfl (by decide) branch]
  exact arrived (a:=e) p rfl 0 z

theorem at59 (h : Ready disk slide a.mem) (p : Placement sp slide)
    (pos : a.pc = pc slide 59) : run slide a = some (done slide a (imm 59)) := by
  let b : CPU := {a with pc := pc slide 60,reg := set a.reg 0 (imm 59)}
  have mov : applyWord validate[59]! ⟨a,none⟩ = some ⟨b,none⟩ := by
    change some (α:=Cursor) ⟨{a with pc := a.pc+4,reg := set a.reg 0 (imm 59)},none⟩ = _
    rw [pos]; rfl
  have branch : applyWord validate[60]! ⟨b,none⟩ = some ⟨done slide a (imm 59),none⟩ := rfl
  rw [run,advance h pos (by decide) mov,
    advance (a:=b) h (i:=60) rfl (by decide) branch]
  exact arrived p rfl 2 none

theorem at61 (h : Ready disk slide a.mem) (p : Placement sp slide)
    (pos : a.pc = pc slide 61) : run slide a = some (done slide a (imm 61)) := by
  let b : CPU := {a with pc := pc slide 62,reg := set a.reg 0 (imm 61)}
  have mov : applyWord validate[61]! ⟨a,none⟩ = some ⟨b,none⟩ := by
    change some (α:=Cursor) ⟨{a with pc := a.pc+4,reg := set a.reg 0 (imm 61)},none⟩ = _
    rw [pos]; rfl
  have branch : applyWord validate[62]! ⟨b,none⟩ = some ⟨done slide a (imm 61),none⟩ := rfl
  rw [run,advance h pos (by decide) mov,
    advance (a:=b) h (i:=62) rfl (by decide) branch]
  exact arrived p rfl 2 none

theorem at63 (h : Ready disk slide a.mem) (p : Placement sp slide)
    (pos : a.pc = pc slide 63) : run slide a = some (done slide a (imm 63)) := by
  let b : CPU := {a with pc := pc slide 64,reg := set a.reg 0 (imm 63)}
  have mov : applyWord validate[63]! ⟨a,none⟩ = some ⟨b,none⟩ := by
    change some (α:=Cursor) ⟨{a with pc := a.pc+4,reg := set a.reg 0 (imm 63)},none⟩ = _
    rw [pos]; rfl
  rw [run,advance h pos (by decide) mov]
  exact arrived p rfl 3 none

#print axioms arrived
#print axioms advance
#print axioms at55
#print axioms at59
#print axioms at61
#print axioms at63
end Fastpq.Security.DeployPhysicalExit
