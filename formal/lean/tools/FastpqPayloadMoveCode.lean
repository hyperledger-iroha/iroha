import FastpqPayloadAdmission

/-! Encoder return test and the thirteen vector registers' worth of
state moved into the finalizer frame. Only Q0, Q1 and Q2 are live.
The input and output addresses use SP and FP respectively. -/
namespace Fastpq.Security.PayloadNative.Copy
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFile (instructions)
open DeployVerify (contents readCode)
open DeployConsumer (Image)
set_option maxHeartbeats 600000
set_option maxRecDepth 20000

def gate : List Nat := [0x394343f5,0x7103febf,0x54000480]
def body : List Nat :=
  [0x3dc033e2,0xad4407e0,0xad3c87a0,0xad4507e0,0x3c9b03a0,0xad3e0ba1,
   0xad4207e0,0xad3a87a0,0xad4307e0,0xad3b87a0,0xad4007e0,0xad3887a0,
   0xad4107e0,0xad3987a0,0x910343e0,0xd103c3a1,0x94b0cf84]

def check (disk : Stack) : Bool :=
  DeployFlow.Normal.HashReturn.check disk && contents disk 0x105169b94 gate &&
    contents disk 0x105169c2c body

theorem base {disk : Stack} (ok : check disk = true) :
    DeployFlow.Normal.HashReturn.check disk = true := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ok.1.1

theorem fetched {disk m : Stack} {s h : Nat}
    (ok : check disk = true) (img : Image disk m h s) :
    instructions m s (s+0x105169b94) 3 = some gate ∧
    instructions m s (s+0x105169c2c) 17 = some body := by
  simp only [check,Bool.and_eq_true_iff] at ok
  exact ⟨readCode img (by decide) (by decide) (by decide) ok.1.2,
    readCode img (by decide) (by decide) (by decide) ok.2⟩

inductive Op where
  | ldr (d off : Nat)
  | ldp (d e off : Nat)
  | stp (d e back : Nat)
  | stur (d back : Nat)
  | sub (d n off : Nat)
  | core (op : GuardSave.Op)
  deriving DecidableEq, Repr

/-- Nonnegative SP offsets for vector reads and negative FP offsets
for writes. The signed pair displacement counts 16-byte registers.
STUR has an unscaled signed displacement. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let e := w/1024%32
  let imm := w/1024%4096
  let k := w/32768%128
  if w/2^22 = 0x3dc00000/2^22 ∧ n = 31 ∧ d < 3 then some (.ldr d (16*imm))
  else if w/2^21 = 0xad400000/2^21 ∧ n = 31 ∧ d < 3 ∧ e < 3 ∧ d ≠ e then
    some (.ldp d e (16*k))
  else if w/2^21 = 0xad200000/2^21 ∧ n = 29 ∧ d < 3 ∧ e < 3 then
    some (.stp d e (16*(128-k)))
  else if w/2^20 = 0x3c900000/2^20 ∧ w/1024%4 = 0 ∧ n = 29 ∧ d < 3 then
    some (.stur d (512-w/4096%512))
  else if w/2^22 = 0xd1000000/2^22 ∧ d < 31 ∧ n < 31 then some (.sub d n imm)
  else (GuardSave.decode w).map Op.core

def top : List Op :=
  [.ldr 2 192,.ldp 0 1 128,.stp 0 1 112,.ldp 0 1 160,.stur 0 80,.stp 1 2 64]
def pair (off : Nat) : List Op := [.ldp 0 1 off,.stp 0 1 (240-off)]
def issue : List Op := [.core (.addSP 0 208),.sub 1 29 240,.core (.call 0x2c33e10)]

theorem decoded :
    gate.mapM DeployFlow.Digest.decode = some [.ldrb 21 31 208,.cmp 21 255,.beq 144] ∧
    body.mapM decode = some (top ++ pair 64 ++ pair 96 ++ pair 0 ++ pair 32 ++ issue) := by
  decide +kernel

structure Local where
  cpu : CPU
  q : Nat → Bytes

def step (t : Local) (op : Op) : Local :=
  let a := t.cpu
  let next := {a with pc := a.pc+4}
  let store := fun back v => {t with cpu := {next with mem := put a.mem ((a.reg 29).toNat-back) v}}
  match op with
  | .ldr d off =>
    ⟨next,fun j => if j = d then get a.mem (a.sp+off) 16 else t.q j⟩
  | .ldp d e off =>
    ⟨next,fun j => if j = d then get a.mem (a.sp+off) 16
      else if j = e then get a.mem (a.sp+off+16) 16 else t.q j⟩
  | .stp d e back => store back (t.q d ++ t.q e)
  | .stur d back => store back (t.q d)
  | .sub d n off => {t with cpu := {next with reg := GuardSave.set a.reg d (a.reg n-off.toUInt64)}}
  | .core op => {t with cpu := GuardSave.step a op}

def invoke (s : Nat) (a : CPU) : Option CPU := do
  let words ← instructions a.mem s a.pc 17
  let ops ← words.mapM decode
  return (ops.foldl step ⟨a,fun _ => []⟩).cpu

def run (s : Nat) (a : CPU) : Option CPU := do
  let b ← DeployFlow.Digest.block s 3 a
  if b.pc = s+0x105169c2c then invoke s b else some b

#print axioms base
#print axioms fetched
#print axioms decoded
end Fastpq.Security.PayloadNative.Copy
