import FastpqDeployRootSites
import FastpqDeployStrictBranches

/-! The two return points of strict's calls to root have different
instruction widths. Word 161 loads X8 before CBZ. Word 185 loads W8
before testing bit zero. Both branch decisions coincide on tags 0 and 1. -/
namespace Fastpq.Security.DeployRootBranch
open GuardSave (CPU set)
open DeployRootSites (Site link index)
open DeployWords (strict strictEntry)
open WideStack (Stack get)
open DecoderRefinement (little writeLE)
open GuardPowerSteps (Kept)
set_option maxRecDepth 16384
set_option maxHeartbeats 140000

inductive Width where
  | x | w
  deriving DecidableEq, Repr

def size : Width → Nat | .x => 8 | .w => 4
def width : Site → Width | .first => .x | .second => .w
def branchSite : Site → DeployStrictExit.Site | .first => .w162 | .second => .w186

/-- LDR Xt or Wt using an unsigned scaled offset from SP.
The zero register is excluded as a destination. -/
def decode (w : Nat) : Option (Width × Nat × Nat) :=
  let d := w%32
  let base := w/32%32
  let imm := w/1024%4096
  if d < 31 ∧ base = 31 then
    if w/2^22 = 0xf9400000/2^22 then some (.x,d,8*imm)
    else if w/2^22 = 0xb9400000/2^22 then some (.w,d,4*imm)
    else none
  else none

def instruction (k : Site) := strict[index k+3]?.bind decode

theorem sites (k : Site) : instruction k = some (width k,8,336) := by
  cases k <;> rfl

def load (m : Stack) (p : Nat) : Width → UInt64
  | .x => (little (get m p 8)).toUInt64
  | .w => (little (get m p 4)).toUInt32.toUInt64

def step (s : CPU) (a : Width × Nat × Nat) : Option CPU :=
  let p := s.sp+a.2.2
  if p+size a.1 ≤ 2^64 then
    some {s with pc := s.pc+4, reg := set s.reg a.2.1 (load s.mem p a.1)}
  else none

def run (k : Site) (slide : Nat) (s : CPU) : Option CPU :=
  ((instruction k).bind (step s)).bind (DeployStrictExit.branch (branchSite k) slide false)

theorem short (m : Stack) (p : Nat) (ok : Bool)
    (tag : get m p 8 = writeLE 8 (if ok then 1 else 0)) :
    get m p 4 = writeLE 4 (if ok then 1 else 0) := by
  have lower : get m p 4 = (get m p 8).take 4 := rfl
  rw [lower,tag]
  cases ok <;> rfl

theorem loaded (k : Site) (m : Stack) (p : Nat) (ok : Bool)
    (tag : get m p 8 = writeLE 8 (if ok then 1 else 0)) :
    load m p (width k) = if ok then 1 else 0 := by
  cases k with
  | first => rw [width, load, tag]; cases ok <;> rfl
  | second => rw [width, load, short m p ok tag]; cases ok <;> rfl

theorem branched (k : Site) (slide : Nat) (s : CPU) (ok : Bool)
    (pos : s.pc = link k slide) (room : s.sp+816 < 2^64)
    (tag : get s.mem (s.sp+336) 8 = writeLE 8 (if ok then 1 else 0)) :
    ∃ t, run k slide s = some t ∧ t.sp = s.sp ∧
      t.pc = (if ok then link k slide+8 else slide+strictEntry+4*492) ∧
      t.mem = s.mem ∧ Kept s.reg t.reg := by
  let t : CPU := {s with pc := s.pc+4, reg := set s.reg 8 (if ok then 1 else 0)}
  have span : s.sp+336+size (width k) ≤ 2^64 := by
    cases k <;> simp only [size,width] <;> omega
  have read : (instruction k).bind (step s) = some t := by
    rw [sites,Option.bind_some]
    simp only [step,span,↓reduceIte,loaded k s.mem _ ok tag,t]
  have atBranch : t.pc = slide+strictEntry+4*DeployStrictExit.index (branchSite k) := by
    change s.pc+4 = _
    rw [pos]
    cases k <;> rfl
  have keep : Kept s.reg t.reg := by
    intro i hi _
    simp only [t,GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
  rw [run,read,Option.bind_some]
  cases ok with
  | false =>
    rw [DeployStrictExit.taken _ _ _ _ atBranch (by
      cases k <;> simp [branchSite,DeployStrictExit.holds,DeployStrictExit.test,t,GuardSave.set])]
    exact ⟨_,rfl,rfl,by cases k <;> rfl,rfl,keep⟩
  | true =>
    rw [DeployStrictExit.fallthrough _ _ _ _ atBranch (by
      cases k <;> simp [branchSite,DeployStrictExit.holds,DeployStrictExit.test,t,GuardSave.set])]
    exact ⟨_,rfl,rfl,by change s.pc+4+4 = link k slide+8;rw [pos],rfl,keep⟩

#print axioms sites
#print axioms short
#print axioms loaded
#print axioms branched
end Fastpq.Security.DeployRootBranch
