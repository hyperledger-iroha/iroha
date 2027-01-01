import FastpqDeployDigestReturnCode
import FastpqDeployDigestBytes

/-! Compute the register and memory effects of the fetched blocks.
Both RETs read the stack after the stores. No continuation PC is
supplied to either return instruction. -/
namespace Fastpq.Security.DeployFlow.Digest
open WideStack (Stack put get)
open GuardSave (CPU Bank set)
open DeployFile (instructions)
set_option maxHeartbeats 1600000
set_option maxRecDepth 28000

def frame (r : Bank) (m : Stack) (fp : Nat) :=
  let r := set (set r 29 (load m fp)) 30 (load m (fp+8))
  set (set r 20 (load m (fp-16))) 19 (load m (fp-8))

def back (a : CPU) (m : Stack) : CPU :=
  let r := set a.reg 8 (a.mem (a.sp+239)).toUInt64
  let r := set r 8 (((a.mem (a.sp+239)).toUInt64.toUInt32 ||| 1).toUInt64)
  let r := frame r m (a.sp+544)
  let r := set (set r 22 (load m (a.sp+512))) 21 (load m (a.sp+520))
  ⟨a.sp+560,(load m (a.sp+552)).toNat,r,m⟩

def rawStore (a : CPU) : Stack :=
  inner a.mem (a.sp+208) ((a.reg 20).toNat+223) (a.reg 19).toNat (a.reg 21).toUInt8

def staged (a : CPU) : CPU :=
  let p := (a.reg 19).toNat
  let t := put a.mem (p+1) (get a.mem (a.sp+1) 16)
  let u := put t (p+17) (get t (a.sp+17) 16)
  ⟨a.sp,a.pc+72,set a.reg 8 0,u⟩

def restored (a : CPU) (m : Stack) : CPU :=
  ⟨a.sp+224,(load m (a.sp+216)).toNat,frame a.reg m (a.sp+208),m⟩

variable {s : Nat} {a : CPU}

private theorem narrow (x : UInt8) :
    (x.toUInt64.toUInt32 ||| 1).toUInt64.toUInt8 = x ||| 1 := by
  simp

private theorem folded (rd : instructions a.mem s a.pc n = some code)
    (dec : List.mapM decode code = some ops) :
    block s n a = some (List.foldl step ⟨a,[],false⟩ ops).cpu := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

theorem initial (rd : instructions a.mem s a.pc 13 = some first) :
    block s 13 a = some (back a (rawStore a)) := by
  rw [folded rd decoded.1]
  have fp : ∀ (p : Nat), p+544-16 = p+528 ∧ p+544-8 = p+536 :=
    fun p => ⟨by omega,by omega⟩
  have e := narrow (a.mem (a.sp+239))
  unfold back frame rawStore inner
  dsimp only
  rw [(fp a.sp).1,(fp a.sp).2,← e]
  rfl

theorem entered (rd : instructions a.mem s a.pc 3 = some test) (tag : a.mem a.sp = 255) :
    block s 3 a = some {a with pc := a.pc+120,reg := set a.reg 8 255} := by
  rw [folded rd decoded.2.1]
  change (some {a with pc := a.pc+8+(if decide ((a.mem a.sp).toUInt64.toUInt32.toNat = 255) then 112 else 4),reg := set a.reg 8 (a.mem a.sp).toUInt64}) = _
  rw [tag]
  rfl

theorem moved (rd : instructions a.mem s a.pc 6 = some halves) :
    block s 6 a = some (staged a) := by
  rw [folded rd decoded.2.2.1]
  rfl

theorem exited (rd : instructions a.mem s a.pc 5 = some last) :
    block s 5 a = some (restored a (put a.mem (a.reg 19).toNat [(a.reg 8).toUInt8])) := by
  rw [folded rd decoded.2.2.2.1]
  unfold restored frame
  dsimp only
  rw [show a.sp+208-16 = a.sp+192 by omega,show a.sp+208-8 = a.sp+200 by omega]
  rfl

theorem taken (rd : instructions a.mem s a.pc 2 = some gate) (tag : a.mem (a.sp+160) = 0) :
    block s 2 a = some {a with pc := a.pc+36,reg := set a.reg 8 0} := by
  rw [folded rd decoded.2.2.2.2]
  change (some {a with pc := a.pc+4+(if (a.mem (a.sp+160)).toUInt64.toNat%2 = 0 then 32 else 4),reg := set a.reg 8 (a.mem (a.sp+160)).toUInt64}) = _
  rw [tag]
  rfl

#print axioms initial
#print axioms entered
#print axioms moved
#print axioms exited
#print axioms taken
end Fastpq.Security.DeployFlow.Digest
