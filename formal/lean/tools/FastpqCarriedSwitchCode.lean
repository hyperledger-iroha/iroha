import FastpqAuthorityAdmission

/-! Indexed dispatch at the public-key constructor. The index comes
from the low byte of X0. LDRH reads two bytes from the running image
after the stores, and BR reads its destination from X10. -/
namespace Fastpq.Security.CarriedNative.Switch
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployVerify (contents readCode)
open DeployFile (instructions pos)
open NoritoProof (Bytes)
open DecoderRefinement (little)
set_option maxHeartbeats 850000
set_option maxRecDepth 16000

def prologue : List Nat := [0x92401c08,0xd10103ff,0xa9024ff4,0xa9037bfd,0x9100c3fd,0xaa0103f3,
    0xb0062969,0x912f4129,0x1000008a,0x7868792b,0x8b0b094a,0xd61f0140]
def epilogue : List Nat := [0xa9437bfd,0xa9424ff4,0x910103ff,0xd65f03c0]
def table : Nat := 0x1142abbd0
def row : Bytes := [48,1]

def check (disk : Stack) :=
  DeployFlow.Normal.HashReturn.check disk &&
    contents disk 0x107d7e580 prologue && contents disk 0x107d7ed40 epilogue &&
    get disk (pos DeployMach.image.constants table) 2 == row

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1.1

theorem fetched {disk m : Stack} {s h : Nat} (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x107d7e580) 12 = some prologue ∧
    instructions m s (s+0x107d7ed40) 4 = some epilogue ∧ get m (s+table) 2 = row := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.1.2,
    readCode img (by decide) (by decide) (by decide) ok.1.2,
    img.text.region (p:=table) (b:=row) (.inr rfl) (by decide) (eq_of_beq ok.2)⟩

inductive Op where
  | byte (d n : Nat)
  | adrp (d pages : Nat)
  | addI (d n k : Nat)
  | adr (d k : Nat)
  | ldrh (d n m : Nat)
  | addShift (d n m k : Nat)
  | br (n : Nat)
  | release (k : Nat)
  | core (op : GuardSave.Op)
  deriving DecidableEq, Repr

/-- Selected forms with positive PC-relative offsets, mask #255,
UXTX-scaled halfword index, and LSL for the target displacement. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let imm := w/32%2^18*4+w/2^29%4
  let k := w/1024%4096
  if w/1024 = 0x92401c00/1024 ∧ d < 31 ∧ n < 31 then some (.byte d n)
  else if w/2^31 = 1 ∧ w/2^23%64 = 32 ∧ d < 31 then some (.adrp d imm)
  else if w/2^31 = 0 ∧ w/2^23%64 = 32 ∧ d < 31 then some (.adr d imm)
  else if w/2^22 = 0x91000000/2^22 ∧ d < 31 ∧ n < 31 then some (.addI d n k)
  else if w/2^22 = 0x91000000/2^22 ∧ d = 31 ∧ n = 31 then some (.release k)
  else if w/2^21 = 0x78600000/2^21 ∧ w/1024%64 = 30 ∧ d < 31 ∧ n < 31 ∧ m < 31 then
    some (.ldrh d n m)
  else if w/2^21 = 0x8b000000/2^21 ∧ d < 31 ∧ n < 31 ∧ m < 31 then
    some (.addShift d n m (w/1024%64))
  else if w/1024 = 0xd61f0000/1024 ∧ d = 0 ∧ n < 31 then some (.br n)
  else (GuardSave.decode w).map Op.core

def opening : List Op := [.byte 8 0,.core (.subSP 64),.core (.stp 20 19 32),
  .core (.stp 29 30 48),.core (.addSP 29 48),.core (.mov 19 1)]
def locate : List Op := [.adrp 9 0xc52d,.addI 9 9 0xbd0,.adr 10 16]
def jump : List Op := [.ldrh 11 9 8,.addShift 10 10 11 2,.br 10]
def closing : List Op := [.core (.ldp 29 30 48),.core (.ldp 20 19 32),.release 64,.core (.ret 30)]

theorem decoded : prologue.mapM decode = some (opening ++ locate ++ jump) ∧
    epilogue.mapM decode = some closing := by decide +kernel

def step (a : CPU) (op : Op) : CPU :=
  let r := a.reg
  let next := {a with pc := a.pc+4}
  let write := fun d v => {next with reg := set r d v}
  match op with
  | .byte d n => write d ((r n) &&& 255)
  | .adrp d k => write d (((a.pc/4096+k)*4096).toUInt64)
  | .addI d n k => write d ((r n).toNat+k).toUInt64
  | .adr d k => write d (a.pc+k).toUInt64
  | .ldrh d n m =>
    let ptr := ((r n).toNat+2*(r m).toNat)%2^64
    write d (little (get a.mem ptr 2)).toUInt64
  | .addShift d n m k => write d ((r n).toNat+(r m).toNat*2^k).toUInt64
  | .br n => {a with pc := (r n).toNat}
  | .release k => {next with sp := (a.sp+k)%2^64}
  | .core op => GuardSave.step a op

def block (s n : Nat) (a : CPU) : Option CPU := do
  let ws ← instructions a.mem s a.pc n
  let ops ← ws.mapM decode
  return ops.foldl step a

def run (s : Nat) (a : CPU) := block s 12 a
def leave (s : Nat) (a : CPU) := block s 4 a

theorem folded {a : CPU} {s n : Nat} {ws : List Nat} {ops : List Op}
    (rd : instructions a.mem s a.pc n = some ws) (dec : ws.mapM decode = some ops) :
    block s n a = some (ops.foldl step a) := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

#print axioms base
#print axioms fetched
#print axioms decoded
#print axioms folded
end Fastpq.Security.CarriedNative.Switch
