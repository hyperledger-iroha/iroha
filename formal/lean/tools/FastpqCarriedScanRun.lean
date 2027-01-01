import FastpqCarriedScan

/-! Execute the length and byte checks through the branch to the common
epilogue. The four blocks use X0, X1 and W8 as scratch. The W8 left by
the scan is dead after the branch. -/
namespace Fastpq.Security.CarriedNative.Scan
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFile (instructions)
open GuardSave (CPU set)
set_option maxRecDepth 20000
set_option maxHeartbeats 1200000

inductive Op where
  | page (pages : Nat)
  | add (delta : Nat)
  | cmpLength (n : Nat)
  | bne (off : Nat)
  | zero
  | len (n : Nat)
  | load (k : Nat)
  | test
  | select
  | jump (forward : Bool) (off : Nat)
  deriving DecidableEq, Repr

/-- Restricted forms for the live registers of these four blocks. -/
def parse (w : Nat) : Option Op :=
  let k := w/1024%4096
  let j := w%2^26
  if w/2^31 = 1 ∧ w/2^23%64 = 32 ∧ w%32 = 0 then
    some (.page (w/32%2^18*4+w/2^29%4))
  else if w/2^22 = 0x244 ∧ w%1024 = 0 then some (.add k)
  else if w/2^22 = 0x3c4 ∧ w%1024 = 95 then some (.cmpLength k)
  else if w/2^23 = 0xa8 ∧ w%32 = 1 then some (.bne (w/32%524288*4))
  else if w = 0xd2800000 then some .zero
  else if w/2^21 = 0x294 ∧ w%32 = 1 then some (.len (w/32%65536))
  else if w/2^22 = 0xe5 ∧ w%1024 = 19*32+8 then some (.load k)
  else if w = 0x7100011f then some .test
  else if w = 0x9a9f0000 then some .select
  else if w/2^26 = 5 then
    some (if j < 2^25 then .jump true (j*4) else .jump false ((2^26-j)*4))
  else none

theorem parsed :
    head.mapM parse = some [.page 0xc52e,.add 5,.cmpLength 32,.bne 264] ∧
    yes.mapM parse = some [.zero,.len 38,.jump true 448] ∧
    short.mapM parse = some [.len 38,.jump true 440] ∧
    last.mapM parse = some [.load 31,.test,.select,.len 38,.jump false 32] := by decide +kernel

def byte (a : CPU) (k : Nat) := a.mem ((a.reg 19).toNat+k)

def step (state : CPU × Bool) (o : Op) : CPU × Bool :=
  let a := state.1
  let z := state.2
  let b := {a with pc := a.pc+4}
  let write := fun d v => ({b with reg := set a.reg d v},z)
  match o with
  | .page n => write 0 ((a.pc/4096+n)*4096).toUInt64
  | .add k => write 0 (a.reg 0 + k.toUInt64)
  | .cmpLength n => (b,a.reg 2 == n.toUInt64)
  | .bne k => (if z then b else {a with pc := a.pc+k},z)
  | .zero => write 0 0
  | .len n => write 1 n.toUInt64
  | .load k => write 8 (byte a k).toUInt64
  | .test => (b,(a.reg 8).toUInt32 == 0)
  | .select => write 0 (if z then a.reg 0 else 0)
  | .jump f k => ({a with pc := if f then a.pc+k else a.pc-k},z)

def block (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let ops ← ws.mapM parse
  return (ops.foldl step (a,false)).1

def scan (s : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc 62
  let ps ← decode ws
  let r := walk (byte a) a.pc (a.reg 8).toUInt8 ps
  return {a with pc := r.1, reg := set a.reg 8 r.2.toUInt64}

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 4 a
  if b.pc = s+0x107d7eb84 then block s 2 b else
    let c ← scan s b
    if c.pc = s+0x107d7eb78 then block s 3 c else block s 5 c

def error (s : Nat) := (s+0x1142ac005).toUInt64

def beginAt (s : Nat) (a : CPU) (p : Nat) :=
  {a with pc := s+p, reg := set a.reg 0 (error s)}

def doneAt (s : Nat) (a : CPU) (x : UInt64) :=
  {a with pc := s+0x107d7ed40, reg := set (set a.reg 0 x) 1 38}

private theorem adr {s pc : Nat} (page : s % 4096 = 0) (pos : pc = s+0x107d7ea70) :
    ((pc/4096+0xc52e)*4096).toUInt64 + (5 : Nat).toUInt64 = error s := by
  unfold Nat.toUInt64
  rw [← UInt64.ofNat_add]
  unfold error Nat.toUInt64
  apply congrArg UInt64.ofNat
  omega

theorem initial {s : Nat} {a : CPU} (code : Code a.mem s)
    (page : s % 4096 = 0) (pos : a.pc = s+0x107d7ea70) :
    block s 4 a = some (beginAt s a (if a.reg 2 = 32 then 0x107d7ea80 else 0x107d7eb84)) := by
  unfold block
  rw [pos,code.start]
  simp only [Option.bind_eq_bind,Option.bind_some,parsed.1,List.foldl_cons,List.foldl_nil,
    step,GuardSave.set,↓reduceIte,show (2 : Nat) ≠ 0 by decide,adr page pos]
  have eq : (32 : Nat).toUInt64 = 32 := rfl
  have set0 : set (set a.reg 0 (((a.pc/4096+0xc52e)*4096).toUInt64)) 0 (error s) =
      set a.reg 0 (error s) := by funext i;by_cases h : i = 0 <;> simp [GuardSave.set,h]
  rw [set0]
  by_cases len : a.reg 2 = 32 <;>
    simp [eq,len,beginAt,pos,Nat.add_assoc]

theorem wrong {s : Nat} {a : CPU} (code : Code a.mem s) (pos : a.pc = s+0x107d7eb84)
    (x0 : a.reg 0 = error s) :
    block s 2 a = some (doneAt s a (error s)) := by
  unfold block
  rw [pos,code.bad]
  simp only [Option.bind_eq_bind,Option.bind_some,parsed.2.2.1,List.foldl_cons,List.foldl_nil,step]
  have r : set a.reg 0 (error s) = a.reg := by
    funext i
    by_cases h : i = 0 <;> simp [GuardSave.set,h,x0]
  unfold doneAt
  rw [r,show a.pc+4+440 = s+0x107d7ed40 by omega]
  rfl

theorem early {s : Nat} {a : CPU} (code : Code a.mem s) (pos : a.pc = s+0x107d7eb78) :
    block s 3 a = some (doneAt s a 0) := by
  unfold block
  rw [pos,code.good]
  simp only [Option.bind_eq_bind,Option.bind_some,parsed.2.1,List.foldl_cons,List.foldl_nil,step]
  rw [show a.pc+4+4+448 = s+0x107d7ed40 by omega]
  rfl

def loaded (a : CPU) := {a with reg := set a.reg 8 (byte a 31).toUInt64}

theorem finalByte {s : Nat} {a : CPU} (code : Code a.mem s) (pos : a.pc = s+0x107d7ed50)
    (x0 : a.reg 0 = error s) :
    block s 5 a = some (doneAt s (loaded a) (if byte a 31 = 0 then error s else 0)) := by
  unfold block
  rw [pos,code.tail]
  simp only [Option.bind_eq_bind,Option.bind_some,parsed.2.2.2,List.foldl_cons,List.foldl_nil,step,
    GuardSave.set,↓reduceIte,show (0 : Nat) ≠ 8 by decide,x0]
  have b : ((byte a 31).toUInt64.toUInt32 == 0) = decide (byte a 31 = 0) := by
    generalize byte a 31 = v
    rw [Bool.eq_iff_iff,beq_iff_eq,decide_eq_true_eq]
    rw [← UInt32.toNat_inj,← UInt8.toNat_inj]
    simp
  rw [show a.pc+4+4+4+4-32 = s+0x107d7ed40 by omega,b]
  simp only [decide_eq_true_eq]
  rfl

#print axioms parsed
#print axioms initial
#print axioms wrong
#print axioms early
#print axioms finalByte
end Fastpq.Security.CarriedNative.Scan
