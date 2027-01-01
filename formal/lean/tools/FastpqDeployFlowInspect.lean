import FastpqDeployFlowStore
import FastpqDeployDalekMemory

/-! Follow the result from SP+160 into the caller's LDR, CMN and B.EQ.
Only the Z flag is consumed by the conditional branch. -/
namespace Fastpq.Security.DeployFlow.Inspect
open WideStack (Stack get)
open GuardSave (CPU set)
open DeployFile (instructions)
open DeployConsumer (Image)
open DeployAdmission (callerCheck)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 1200000
set_option maxRecDepth 26000

def start : Nat := 0x1019963dc
def words : List Nat := [0xf94053e8,0xb100051f,0x54000320]
def check (disk : Stack) := callerCheck disk && DeployVerify.contents disk start words

theorem base {disk : Stack} (ok : check disk = true) : callerCheck disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

/-- Decode unsigned-offset LDR Xd from SP, CMN immediate on that
register and a forward B.EQ. Reject other encodings. -/
def branch (a : CPU) (load add jump : Nat) : Option CPU :=
  let dst := load%32
  let addr := a.sp+(load/1024%4096)*8
  let imm := add/1024%4096
  let offset := (jump/32%524288)*4
  let x := little (get a.mem addr 8)
  if load/4194304 = 0xf9400000/4194304 ∧ load/32%32 = 31 ∧ dst < 31 ∧
      add/4194304 = 0xb1000000/4194304 ∧ add/32%32 = dst ∧ add%32 = 31 ∧
      jump/16777216 = 0x54 ∧ jump%32 = 0 ∧ jump/32%524288 < 262144 ∧ addr+8 ≤ 2^64 then
    some {a with reg := set a.reg dst x.toUInt64, pc := if (x+imm)%2^64 = 0 then a.pc+8+offset else a.pc+12}
  else none

def run (s : Nat) (a : CPU) : Option CPU := do
  let [load,add,jump] ← instructions a.mem s a.pc 3 | none
  branch a load add jump

variable {disk m : Stack} {s h : Nat} {a : CPU}

theorem code (img : Image disk m h s) (ok : check disk = true) :
    instructions m s (s+start) 3 = some words := by
  exact DeployVerify.readCode img (by decide) (by decide) (by decide)
    (show DeployVerify.contents disk start words = true from (Bool.and_eq_true_iff.mp ok).2)

def next (a : CPU) (s tag : Nat) : CPU :=
  {a with reg := set a.reg 8 tag.toUInt64, pc := s+(if tag = 0xffffffffffffffff then 0x101996448 else 0x1019963e8)}

theorem taken (img : Image disk a.mem h s) (ok : check disk = true)
    (pos : a.pc = s+start) (room : a.sp+168 ≤ 2^64) {tag : Nat}
    (bound : tag < 2^64) (read : get a.mem (a.sp+160) 8 = writeLE 8 tag) :
    run s a = some (next a s tag) := by
  unfold run
  rw [pos,code img ok]
  change branch a 0xf94053e8 0xb100051f 0x54000320 = _
  have load : little (get a.mem (a.sp+160) 8) = tag := by
    rw [read,DeployDalekMemory.littleWord,Nat.mod_eq_of_lt bound]
  have zero : (tag+1)%2^64 = 0 ↔ tag = 0xffffffffffffffff := by omega
  have step : branch a 0xf94053e8 0xb100051f 0x54000320 =
      some {a with reg := set a.reg 8 tag.toUInt64, pc := if (tag+1)%2^64 = 0 then a.pc+8+100 else a.pc+12} := by
    unfold branch
    dsimp only
    split
    · change some {a with reg := set a.reg 8 (little (get a.mem (a.sp+160) 8)).toUInt64, pc := if (little (get a.mem (a.sp+160) 8)+1)%2^64 = 0 then a.pc+8+100 else a.pc+12} = _
      rw [load]
    · rename_i no
      exact False.elim (no ⟨rfl,rfl,by decide,rfl,rfl,rfl,rfl,rfl,by decide,room⟩)
  rw [step,pos,next]
  simp only [zero]
  split <;> rfl

#print axioms base
#print axioms code
#print axioms taken
end Fastpq.Security.DeployFlow.Inspect
